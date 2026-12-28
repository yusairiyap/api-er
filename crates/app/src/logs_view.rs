//! Live logs from files, folders and CloudWatch, together or side by side.
//! The same view is a tab of its own and a section inside a request.

#[path = "log_chips.rs"]
mod log_chips;
#[path = "log_lines.rs"]
mod log_lines;
#[path = "log_table.rs"]
mod log_table;

use crate::kv::{PickWhat, pick};
use crate::log_text::LINE;
use crate::mood::{Mood, mood};
use crate::range_picker;
use crate::state::{Go, settings, state};
use crate::suggest;
use crate::ui::*;
use api_er_core::columns::LogColumn;
use api_er_core::logs::{
    Chip, ERROR_WORDS, Every, Filter, Level, LogEvent, LogLine, Look, Pace, Term, Use, WARN_WORDS, follow,
    level_of, newest_first, set_level_words, trim,
};
use api_er_core::span::Span;
use api_er_core::store::{LineClick, LogSet};
use api_er_core::telnet::{Shown, spell, spelled, unspell};
use api_er_core::trace::{self, Found};
use api_er_core::{Follow, Id, LogKind, LogSource, Response, cloudwatch, new_id};
use gpui_kit::component::dialog::{DialogAction, DialogFooter};
use gpui_kit::component::input::{Enter, RopeExt as _};
use gpui_kit::component::scroll::ScrollbarHandle as _;
use log_lines::{Grip, Touch, above, row_at};
use log_table::Chooser;
use std::collections::HashMap;

/// Lines to hold, of all logs together.
const KEEP: usize = 50_000;

/// The list of sources was edited and should be saved by the owner.
pub struct SourcesChanged(pub Vec<LogSource>);

/// Another part of the answer was chosen to follow.
pub struct FollowChanged(pub Follow);

/// The lines that belong to the last answer of a request.
struct Trail {
    how: Follow,
    /// What the last answer has. `None` before the first one.
    found: Option<Vec<Found>>,
    /// Someone wants to see all lines, until the next answer.
    rests: bool,
}

/// How often to refresh: on the button, and in its menu.
pub(crate) const EVERY: [(Every, &str, &str); 8] = [
    (Every::Usual, "Auto", "Auto, as fast as the log allows"),
    (Every::Seconds(1), "1 s", "Every second"),
    (Every::Seconds(5), "5 s", "Every 5 seconds"),
    (Every::Seconds(10), "10 s", "Every 10 seconds"),
    (Every::Seconds(30), "30 s", "Every 30 seconds"),
    (Every::Seconds(60), "1 min", "Every minute"),
    (Every::Seconds(300), "5 min", "Every 5 minutes"),
    (Every::Hand, "By hand", "Only when I refresh"),
];

/// What a click on a line can do.
pub const CLICKS: [(LineClick, IconName, &str); 3] = [
    (LineClick::Select, IconName::TextCursor, "Only select text"),
    (LineClick::Open, IconName::Rows2, "Open the line in place"),
    (LineClick::Popup, IconName::AppWindow, "Open the line in a popup"),
];

/// Where the state of the Logs tab is kept, beside those of the requests.
pub const LOGS_TAB: &str = "logs";

/// The logs of a saved request, or of the Logs tab.
struct Lent {
    /// The request.
    id: Id,
    name: String,
    logs: Vec<LogSource>,
}

/// The same files or groups, whatever they are called.
fn has(all: &[LogSource], s: &LogSource) -> bool {
    all.iter().any(|x| x.kind == s.kind)
}

/// Whose logs could be watched here too. Those with nothing new are left out.
fn lenders(here: &[LogSource], cx: &App) -> Vec<Lent> {
    let st = state(cx).read(cx);
    let new =
        |all: &[LogSource]| -> Vec<LogSource> { all.iter().filter(|s| !has(here, s)).cloned().collect() };
    let requests = st.collections.iter().flat_map(|c| {
        c.requests(None).into_iter().filter(|r| !r.logs.is_empty()).map(|r| {
            let folder = c.path_to(&r.id).and_then(|p| p.last().map(|f| f.name.clone())).unwrap_or_default();
            Lent { id: r.id.clone(), name: format!("{folder} / {}", r.name), logs: new(&r.logs) }
        })
    });
    let tab = [Lent { id: LOGS_TAB.into(), name: "Logs tab".into(), logs: new(&st.logs) }];
    let saved = st.log_sets.iter().map(|s| Lent {
        id: s.id.clone(),
        name: format!("Saved / {}", s.name),
        logs: new(&s.logs),
    });
    tab.into_iter().chain(saved).chain(requests).filter(|l| !l.logs.is_empty()).collect()
}

/// What an empty filter field says.
fn hint(hide: bool) -> &'static str {
    if hide { "Hide, then Enter" } else { "Filter, then Enter" }
}

/// The names of the colours a chip can have, in the order of `Skin::hues`.
const HUES: [&str; 6] = ["Blue", "Orange", "Green", "Yellow", "Pink", "Purple"];

/// Room for a scrollbar beside the lines.
const BAR: Pixels = px(12.);

/// Lines that pass the filter.
#[derive(Clone)]
struct Column {
    /// Of one log, or of all.
    source: Option<Id>,
    /// Indexes into `lines`, the newest on top.
    rows: Rc<Vec<usize>>,
    /// The row with the longest text: it says how far the list scrolls sideways.
    longest: usize,
    /// How wide it is, 0 until it is measured.
    wide: Pixels,
    /// How high each row is.
    sizes: Rc<Vec<Size<Pixels>>>,
}

struct Status {
    ok: bool,
    text: String,
    mfa: bool,
    /// Connecting or searching.
    busy: bool,
}

pub struct LogsView {
    sources: Vec<LogSource>,
    tasks: HashMap<Id, tokio::task::AbortHandle>,
    status: HashMap<Id, Status>,
    /// An MFA code is on its way to AWS.
    unlocking: bool,
    hidden: Vec<Id>,
    lines: Vec<Rc<LogLine>>,
    shown: Vec<Column>,
    /// What is being typed.
    typed: Entity<InputState>,
    /// Entered before. Together with what is typed they make the filter.
    terms: Vec<Term>,
    /// The one that is being typed again.
    editing: Option<Term>,
    /// What is typed hides lines instead of picking them.
    hide: bool,
    filter: Filter,
    /// Whose logs these are. How they are left is kept under this name.
    whose: Option<Id>,
    /// Only beside a request.
    trail: Option<Trail>,
    split: bool,
    /// Columns of a table, shown instead of the lines when `table` is on.
    columns: Vec<LogColumn>,
    table: bool,
    chooser: Option<Chooser>,
    /// How many letters wide each column has grown.
    letters: Vec<usize>,
    /// The width of a letter of a line.
    ch: Pixels,
    /// New lines wait here while paused.
    held: Vec<LogLine>,
    paused: bool,
    stick: bool,
    /// What is open and selected, and what the pointer does.
    touch: Touch,
    /// The height of a closed line.
    row: Pixels,
    focus: FocusHandle,
    scroll: Vec<Grip>,
    /// The chip a dragged one is over, and whether it goes after it.
    landing: Option<(usize, bool)>,
    /// What makes a line an error and a warning, as the lines here were read.
    words: (String, String),
    tx: tokio::sync::mpsc::UnboundedSender<LogEvent>,
    pace: tokio::sync::watch::Sender<Pace>,
    _pump: Task<()>,
    _subs: [Subscription; 4],
}

impl EventEmitter<SourcesChanged> for LogsView {}
impl EventEmitter<FollowChanged> for LogsView {}

impl LogsView {
    pub fn new(sources: Vec<LogSource>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let words = chosen_words(cx);
        set_level_words(&words.0, &words.1);
        let typed = input("", hint(false), window, cx);
        let _subs = [
            cx.subscribe_in(&typed, window, |this, _, e: &InputEvent, w, cx| match e {
                InputEvent::Change => this.typed(w, cx),
                InputEvent::PressEnter { .. } => this.enter(w, cx),
                _ => {}
            }),
            cx.observe(&typed, |_, t, cx| crate::soft::paint(&t, spelled, cx)),
            cx.observe_global::<crate::theme::Skin>(|this, cx| crate::soft::paint(&this.typed, spelled, cx)),
            cx.observe(&state(cx), |this, _, cx| {
                let every = settings(cx).log_every;
                if this.pace.borrow().every != every {
                    this.pace.send_modify(|p| p.every = every);
                    cx.notify();
                }
                this.relevel(cx);
            }),
        ];
        let _pump = cx.spawn(async move |this, cx| {
            while let Some(e) = rx.recv().await {
                // Drain bursts so a busy log costs one redraw, not thousands.
                let mut batch = vec![e];
                while let Ok(e) = rx.try_recv() {
                    batch.push(e);
                }
                if this.update(cx, |this, cx| this.take(batch, cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(60)).await;
            }
        });
        let mut v = Self {
            sources,
            tasks: HashMap::new(),
            status: HashMap::new(),
            unlocking: false,
            hidden: vec![],
            lines: vec![],
            shown: vec![],
            typed,
            terms: vec![],
            editing: None,
            hide: false,
            filter: Filter::default(),
            whose: None,
            trail: None,
            split: false,
            columns: vec![],
            table: false,
            chooser: None,
            letters: vec![],
            ch: px(8.),
            held: vec![],
            paused: false,
            stick: true,
            touch: Touch::default(),
            row: px(20.),
            focus: cx.focus_handle(),
            scroll: vec![],
            landing: None,
            words,
            tx,
            pace: tokio::sync::watch::Sender::new(Pace { every: settings(cx).log_every, ..Pace::default() }),
            _pump,
            _subs,
        };
        for s in v.sources.clone() {
            v.start(s);
        }
        v.refilter(cx);
        v
    }

    fn start(&mut self, s: LogSource) {
        let tx = self.tx.clone();
        let id = s.id.clone();
        let task = RT.spawn(follow(s, self.pace.subscribe(), move |e| {
            let _ = tx.send(e);
        }));
        if let Some(old) = self.tasks.insert(id, task.abort_handle()) {
            old.abort();
        }
    }

    fn take(&mut self, batch: Vec<LogEvent>, cx: &mut Context<Self>) {
        let mut fresh: Vec<LogLine> = vec![];
        for e in batch {
            match e {
                LogEvent::Status { source, ok, text, mfa, busy } => {
                    self.status.insert(source, Status { ok, text, mfa, busy });
                }
                LogEvent::Lines(l) => fresh.extend(l),
            }
        }
        crate::usage::came(fresh.len(), fresh.iter().map(|l| l.text.len()).sum());
        if self.paused {
            self.held.extend(fresh);
            let asked = self.asked();
            trim(&mut self.held, KEEP, &asked);
        } else {
            self.push(fresh, cx);
        }
        cx.notify();
    }

    /// The logs that show what a query found, which comes only once.
    fn asked(&self) -> Vec<Id> {
        let asks =
            |s: &&LogSource| matches!(&s.kind, LogKind::CloudWatch { query, .. } if !query.trim().is_empty());
        self.sources.iter().filter(asks).map(|s| s.id.clone()).collect()
    }

    fn push(&mut self, fresh: Vec<LogLine>, cx: &mut Context<Self>) {
        if fresh.is_empty() {
            return;
        }
        let tops = if self.stick { None } else { self.tops() };
        self.lines.extend(fresh.into_iter().map(Rc::new));
        // Several logs arrive in turns, each with a past of its own.
        self.lines.sort_by_key(|l| l.at);
        let asked = self.asked();
        if trim(&mut self.lines, KEEP, &asked) {
            self.forget();
        }
        self.refilter(cx);
        // New lines on top push the rest down: whoever reads further down stays with their line.
        for ((top, was), (c, g)) in tops.into_iter().flatten().zip(self.shown.iter().zip(&self.scroll)) {
            let now = c.rows.iter().position(|i| Rc::ptr_eq(&self.lines[*i], &top));
            if let Some(now) = now {
                let to = g.offset();
                g.list.base_handle().set_offset(point(to.x, to.y - (above(&c.sizes, now) - was)));
            }
        }
    }

    /// The line at the top of each column, and how far down it starts.
    fn tops(&self) -> Option<Vec<(Rc<LogLine>, Pixels)>> {
        self.shown
            .iter()
            .zip(&self.scroll)
            .map(|(c, g)| {
                let row = row_at(&c.sizes, -g.offset().y);
                Some((self.lines[*c.rows.get(row)?].clone(), above(&c.sizes, row)))
            })
            .collect()
    }

    /// Look as these logs were left the last time, and keep how they are left from now on.
    pub fn recall(&mut self, whose: &str, window: &mut Window, cx: &mut Context<Self>) {
        let look = state(cx).read(cx).log_look(whose);
        self.whose = Some(whose.into());
        self.hidden = look.off;
        self.hidden.retain(|h| self.sources.iter().any(|s| s.id == *h));
        self.terms = look.chips.iter().filter_map(Chip::term).collect();
        (self.filter.any, self.filter.level) = (look.any, look.level);
        (self.split, self.hide) = (look.split, look.hide);
        (self.columns, self.table) = (look.columns, look.table);
        (self.chooser, self.letters) = (None, vec![]);
        self.set_span(look.span, cx);
        self.typed.update(cx, |t, cx| t.set_placeholder(hint(look.hide), window, cx));
        self.refilter(cx);
    }

    /// The request or saved logs these belong to, or [`LOGS_TAB`].
    pub fn whose(&self) -> &str {
        self.whose.as_deref().unwrap_or(LOGS_TAB)
    }

    fn look(&self) -> Look {
        Look {
            off: self.hidden.clone(),
            chips: self.terms.iter().map(Chip::from).collect(),
            any: self.filter.any,
            level: self.filter.level,
            split: self.split,
            hide: self.hide,
            span: self.pace.borrow().span,
            columns: self.columns.clone(),
            table: self.table,
        }
    }

    /// Saves these logs and their filter under the name it is given, and opens that.
    fn keeper(&self, cx: &App) -> impl Fn(String, &mut App) + use<> {
        let mut look = self.look();
        // What is still being typed belongs to it too.
        look.chips.extend(self.typing(cx).as_ref().map(Chip::from));
        let logs = self.sources.clone();
        move |name, cx| {
            let set = LogSet { id: new_id(), name, logs: logs.clone() };
            let (id, look) = (set.id.clone(), look.clone());
            state(cx).update(cx, |s, cx| {
                s.save_log_set(set, cx);
                s.save_log_look(&id, look, cx);
                s.go(Go::LogSet(id), cx);
            })
        }
    }

    /// Keep these logs and their filter under a name, in the panel on the left.
    fn save_as(&self, window: &mut Window, cx: &mut Context<Self>) {
        let keep = self.keeper(cx);
        ask_for("Save these logs", "", "Failed payments", "Save", window, cx, move |name, _, cx| {
            keep(name, cx)
        });
    }

    /// A second tab like this one, saved beside the others.
    pub fn duplicate(&self, cx: &mut Context<Self>) {
        let name = state(cx).read(cx).log_set(self.whose()).map_or("Logs".into(), |s| s.name.clone());
        self.keeper(cx)(format!("{name} copy"), cx);
    }

    fn remember(&self, cx: &mut Context<Self>) {
        let Some(whose) = &self.whose else { return };
        let look = self.look();
        // New lines come this way too, and change nothing.
        if state(cx).read(cx).log_look(whose) != look {
            state(cx).update(cx, |s, cx| s.save_log_look(whose, look, cx));
        }
    }

    /// Other words were chosen for errors and warnings.
    fn relevel(&mut self, cx: &mut Context<Self>) {
        let words = chosen_words(cx);
        if self.words == words {
            return;
        }
        set_level_words(&words.0, &words.1);
        self.words = words;
        for l in self.lines.iter_mut() {
            Rc::make_mut(l).level = level_of(&l.text);
        }
        self.held.iter_mut().for_each(|l| l.level = level_of(&l.text));
        self.refilter(cx);
    }

    /// The time the query logs cover, instead of what each says. They start over.
    fn set_span(&mut self, span: Option<Span>, cx: &mut Context<Self>) {
        if self.pace.borrow().span == span {
            return;
        }
        self.pace.send_modify(|p| p.span = span);
        let asked = self.asked();
        self.lines.retain(|l| !asked.contains(&l.source));
        self.held.retain(|l| !asked.contains(&l.source));
        self.forget();
        for s in self.sources.clone() {
            if asked.contains(&s.id) {
                let text = "Searching".into();
                self.status.insert(s.id.clone(), Status { ok: true, text, mfa: false, busy: true });
                self.start(s);
            }
        }
        self.refilter(cx);
    }

    /// Says which logs a time is for, when live ones are beside the queries.
    fn only_for(&self) -> Option<String> {
        let asked = self.asked();
        let shown = self.sources.iter().filter(|s| !self.hidden.contains(&s.id));
        let (queries, live): (Vec<_>, Vec<_>) = shown.partition(|s| asked.contains(&s.id));
        let names = match queries.as_slice() {
            [] => return None,
            [one] => one.name.clone(),
            [one, two] => format!("{} and {}", one.name, two.name),
            more => format!("{} query logs", more.len()),
        };
        (!live.is_empty()).then(|| format!("Applies to {names}. Other logs are not affected."))
    }

    /// What the query logs cover, on a button.
    fn covers(&self) -> String {
        if let Some(s) = self.pace.borrow().span {
            return s.label();
        }
        let shown = self.sources.iter().filter(|s| !self.hidden.contains(&s.id));
        let mut own = shown.filter_map(|s| match &s.kind {
            LogKind::CloudWatch { query, minutes, between, .. } if !query.trim().is_empty() => {
                Some(between.map_or(Span::Last((*minutes).max(1)), |(a, b)| Span::Between(a, b)))
            }
            _ => None,
        });
        match own.next() {
            Some(first) if own.all(|s| s == first) => first.label(),
            _ => "Own times".into(),
        }
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        self.remember(cx);
        self.filter.terms = self.terms.clone();
        self.filter.terms.extend(self.typing(cx));
        self.filter.must = self.followed().and_then(|f| Term::plain(&f.value, Use::Keep));
        let f = &self.filter;
        let columns: Vec<Option<Id>> = if self.split {
            self.sources.iter().filter(|s| !self.hidden.contains(&s.id)).map(|s| Some(s.id.clone())).collect()
        } else {
            vec![None]
        };
        self.shown = columns
            .into_iter()
            .map(|c| {
                let rows: Vec<usize> = self
                    .lines
                    .iter()
                    .enumerate()
                    .filter(|(_, l)| {
                        c.as_ref().map_or(!self.hidden.contains(&l.source), |c| l.source == *c)
                            && f.matches(l)
                    })
                    .map(|(i, _)| i)
                    .collect();
                let rows = newest_first(&self.lines, &rows);
                // An open line wraps, so it says nothing about the width.
                let open = |l: &Rc<LogLine>| self.touch.open.iter().any(|o| Rc::ptr_eq(&o.line, l));
                let long = |row: &usize| {
                    let l = &self.lines[rows[*row]];
                    if open(l) { 0 } else { l.text.len().min(LINE) }
                };
                let longest = (0..rows.len()).max_by_key(long).unwrap_or(0);
                Column { source: c, rows: Rc::new(rows), longest, wide: px(0.), sizes: Rc::default() }
            })
            .collect();
        self.size_up(cx);
        self.scroll.resize_with(self.shown.len(), Grip::default);
        self.let_go();
        if self.stick {
            for g in &self.scroll {
                let x = g.offset().x;
                g.list.base_handle().set_offset(point(x, px(0.)));
            }
        }
        cx.notify();
    }

    /// Dragging a scrollbar away from the top means "let me read", like the wheel does.
    fn let_go(&mut self) {
        for g in &self.scroll {
            if g.moved.take() && g.offset().y < px(0.) {
                (self.stick, self.touch.follow) = (false, false);
            }
        }
    }

    fn color(&self, source: &str, cx: &App) -> Hsla {
        let ix = self.sources.iter().position(|s| s.id == source).unwrap_or(0);
        let k = skin(cx);
        // More than six sources share neutral; names still tell them apart.
        k.hues.get(ix).copied().unwrap_or(k.muted)
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(SourcesChanged(self.sources.clone()));
        self.refilter(cx);
    }

    fn put(&mut self, s: LogSource, cx: &mut Context<Self>) {
        self.lines.retain(|l| l.source != s.id);
        self.forget();
        match self.sources.iter_mut().find(|x| x.id == s.id) {
            Some(x) => *x = s.clone(),
            None => self.sources.push(s.clone()),
        }
        self.start(s);
        self.changed(cx);
    }

    /// Watch what another request watches, as logs of our own. They look as they do there, but
    /// chips that are here already stay.
    fn borrow_logs(&mut self, from: &str, all: &[LogSource], cx: &mut Context<Self>) {
        let look = state(cx).read(cx).log_look(from);
        if self.terms.is_empty() {
            self.terms = look.chips.iter().filter_map(Chip::term).collect();
            self.filter.any = look.any;
        }
        if self.columns.is_empty() {
            (self.columns, self.table) = (look.columns, look.table);
        }
        if self.sources.is_empty() {
            (self.split, self.filter.level) = (look.split, look.level);
        }
        for s in all {
            if !has(&self.sources, s) {
                let off = look.off.contains(&s.id);
                let s = LogSource { id: new_id(), ..s.clone() };
                if off {
                    self.hidden.push(s.id.clone());
                }
                self.sources.push(s.clone());
                self.start(s);
            }
        }
        self.changed(cx);
    }

    /// Adds a menu of the requests that have logs to a button.
    fn lending(&self, b: Button, all: Vec<Lent>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let me = cx.entity();
        b.dropdown_menu(move |m, _, _| {
            all.iter().fold(m.max_h(px(360.)).scrollable(true), |m, l| {
                let names = l.logs.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ");
                let (me, from, logs) = (me.clone(), l.id.clone(), l.logs.clone());
                m.item(
                    PopupMenuItem::new(format!("{}   {}", l.name, clip(&names)))
                        .on_click(move |_, _, cx| me.update(cx, |v, cx| v.borrow_logs(&from, &logs, cx))),
                )
            })
        })
    }

    fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(t) = self.tasks.remove(id) {
            t.abort();
        }
        self.sources.retain(|s| s.id != id);
        self.hidden.retain(|h| h != id);
        self.lines.retain(|l| l.source != id);
        self.forget();
        self.changed(cx);
    }

    fn visible_text(&self) -> String {
        if self.table {
            return self.table_text();
        }
        let mut out = String::new();
        for c in &self.shown {
            for i in c.rows.iter() {
                let l = &self.lines[*i];
                out.push_str(&format!("{} [{}] {}\n", l.at.format("%H:%M:%S%.3f"), l.origin, l.text));
            }
        }
        out
    }

    fn typing(&self, cx: &App) -> Option<Term> {
        let text = unspell(&self.typed.read(cx).value());
        let mut t = Term::typed(&text, if self.hide { Use::Hide } else { Use::Keep })?;
        if let Some(was) = &self.editing {
            t.hue = was.hue;
            if was.how == Use::Mark && !self.hide {
                t.how = Use::Mark;
            }
        }
        Some(t)
    }

    /// The filter field changed. It draws nothing for control characters, so they get names.
    fn typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (value, at) = (self.typed.read(cx).value(), self.typed.read(cx).cursor());
        let shown = spell(&value);
        if shown != value.as_str() {
            let to = spell(&value[..value.floor_char_boundary(at)]).len().min(shown.len());
            let to = shown.floor_char_boundary(to);
            self.typed.update(cx, |t, cx| {
                t.set_value(shown, window, cx);
                t.set_selected_range(to..to, cx);
            });
        }
        if value.is_empty() {
            self.editing = None;
        }
        self.refilter(cx);
    }

    fn set_hide(&mut self, hide: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.hide = hide;
        self.typed.update(cx, |t, cx| t.set_placeholder(hint(hide), window, cx));
        self.typed.focus_handle(cx).focus(window, cx);
        self.refilter(cx);
    }

    // ---- following the answer ------------------------------------------------------

    /// These logs are beside a request that follows `how`.
    pub fn beside(&mut self, how: Follow, cx: &mut Context<Self>) {
        self.trail = Some(Trail { how, found: None, rests: false });
        self.refilter(cx);
    }

    /// The request was answered: show the lines about it.
    pub fn answered(&mut self, r: Option<&Response>, cx: &mut Context<Self>) {
        let Some(t) = &mut self.trail else { return };
        t.found = Some(r.map(trace::keys).unwrap_or_default());
        t.rests = false;
        self.refilter(cx);
    }

    fn followed(&self) -> Option<&Found> {
        let t = self.trail.as_ref().filter(|t| !t.rests)?;
        trace::pick(&t.how, t.found.as_deref()?)
    }

    fn set_follow(&mut self, how: Follow, cx: &mut Context<Self>) {
        let Some(t) = &mut self.trail else { return };
        t.rests = false;
        if t.how != how {
            t.how = how.clone();
            cx.emit(FollowChanged(how));
        }
        self.refilter(cx);
    }

    fn show_all(&mut self, cx: &mut Context<Self>) {
        self.trail.iter_mut().for_each(|t| t.rests = true);
        self.refilter(cx);
    }

    /// Look for new lines now, and choose how often that happens by itself.
    fn refresher(&self, cx: &mut Context<Self>) -> Div {
        let now = settings(cx).log_every;
        // A time does nothing to a log that is switched off.
        let asked = self.asked().iter().filter(|id| !self.hidden.contains(id)).count();
        let range = (asked > 0).then(|| {
            let me = cx.entity();
            let note = self.only_for();
            let tip = note.clone().unwrap_or_else(|| "The time the queries cover".into());
            Button::new("range")
                .ghost()
                .small()
                .icon(icon(IconName::CalendarClock))
                .label(self.covers())
                .tip(tip)
                .dropdown_caret(true)
                .dropdown(move |spot, w, cx| {
                    let (now, me) = (me.read(cx).pace.borrow().span, me.clone());
                    let note = note.clone();
                    let offer = range_picker::Offer { now, refresh: true, reset: now.is_some(), note };
                    let on = move |s, _: &mut Window, cx: &mut App| me.update(cx, |v, cx| v.set_span(s, cx));
                    range_picker::open(spot, offer, on, w, cx)
                })
        });
        h_flex()
            .children(range)
            .child(
                tool("refresh", IconName::RefreshCw, "Refresh now")
                    .on_click(cx.listener(|this, _, _, _| this.pace.send_modify(|p| p.asked += 1))),
            )
            .children((asked == 0).then(|| {
                Button::new("every")
                    .ghost()
                    .small()
                    .label(EVERY.iter().find(|e| e.0 == now).map_or("Auto", |e| e.1))
                    .tip("How often it refreshes by itself")
                    .dropdown_caret(true)
                    .dropdown_menu(move |m, _, _| {
                        EVERY.iter().fold(m, |m, (every, _, name)| {
                            let every = *every;
                            m.item(PopupMenuItem::new(*name).checked(every == now).on_click(
                                move |_, _, cx| crate::settings_view::edit(cx, |s| s.log_every = every),
                            ))
                        })
                    })
            }))
    }

    /// Chooses what a click on a line does.
    fn click_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let now = settings(cx).log_click;
        let sign = CLICKS.iter().find(|c| c.0 == now).map_or(IconName::Rows2, |c| c.1);
        tool("click", sign, "What a click on a line does").dropdown_menu(move |m, _, _| {
            CLICKS.iter().fold(m, |m, (to, sign, name)| {
                let to = *to;
                m.item(
                    PopupMenuItem::new(*name)
                        .icon(icon(*sign))
                        .checked(to == now)
                        .on_click(move |_, _, cx| crate::settings_view::edit(cx, |s| s.log_click = to)),
                )
            })
        })
    }

    /// What is followed, with a menu to follow something else.
    fn follow_chip(&self, cx: &mut Context<Self>) -> Option<Div> {
        let t = self.trail.as_ref()?;
        let k = skin(cx);
        let now = self.followed().cloned();
        let label = match (&now, &t.how, &t.found) {
            (Some(f), ..) => format!("{} {}", short_name(&f.name), clip(&f.value)),
            _ if t.rests => "Showing all lines".into(),
            (_, Follow::Off, _) => "All answers".into(),
            (_, Follow::Key(n), None) => format!("{} of the next answer", short_name(n)),
            (_, Follow::Key(n), _) => format!("No {} in the answer", short_name(n)),
            (_, Follow::Auto, None) => "The next answer".into(),
            (_, Follow::Auto, _) => "Nothing to follow in the answer".into(),
        };
        let color = if now.is_some() { k.accent } else { k.muted };
        let offers: Vec<Found> =
            trace::offers(t.found.as_deref().unwrap_or_default()).into_iter().cloned().collect();
        let (me, how) = (cx.entity(), t.how.clone());
        let picked = now.as_ref().map(|f| f.name.clone()).filter(|_| matches!(how, Follow::Key(_)));
        let menu = Button::new("follow")
            .ghost()
            .xsmall()
            .icon(icon(IconName::Crosshair).text_color(color))
            .label(label)
            .tip("Shows only the lines with this value of the response")
            .dropdown_caret(true)
            .dropdown_menu(move |m, _, _| {
                let set = |how: Follow| {
                    let me = me.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        me.update(cx, |v, cx| v.set_follow(how.clone(), cx))
                    }
                };
                let mut m = m.max_h(px(360.)).scrollable(true).item(
                    PopupMenuItem::new("Choose for me")
                        .checked(how == Follow::Auto)
                        .on_click(set(Follow::Auto)),
                );
                if !offers.is_empty() {
                    m = m.separator();
                }
                for f in &offers {
                    m = m.item(
                        PopupMenuItem::new(format!("{}   {}", f.name, clip(&f.value)))
                            .checked(picked.as_ref() == Some(&f.name))
                            .on_click(set(Follow::Key(f.name.clone()))),
                    );
                }
                let (me, now) = (me.clone(), how.clone());
                m.separator()
                    .item(PopupMenuItem::new("Another name").icon(icon(IconName::Pencil)).on_click(
                        move |_, w, cx| {
                            let was = if let Follow::Key(k) = &now { k.as_str() } else { "" };
                            let me = me.clone();
                            ask_for(
                                "Follow which value?",
                                was,
                                "referenceId",
                                "Follow",
                                w,
                                cx,
                                move |n, _, cx| me.update(cx, |v, cx| v.set_follow(Follow::Key(n), cx)),
                            )
                        },
                    ))
                    .item(
                        PopupMenuItem::new("Do not follow")
                            .checked(how == Follow::Off)
                            .on_click(set(Follow::Off)),
                    )
            });
        let chip = h_flex()
            .id("following")
            .rounded_full()
            .border_1()
            .border_color(color.opacity(0.5))
            .bg(color.opacity(0.1))
            .child(menu)
            .when(now.is_some(), |d| {
                d.child(
                    tool("all-lines", IconName::X, "Show all lines until the next answer")
                        .xsmall()
                        .on_click(cx.listener(|this, _, _, cx| this.show_all(cx))),
                )
            })
            .test_support();
        Some(self.group("Follow", k.muted, cx).child(chip))
    }

    /// A word in front of the chips it is about.
    fn group(&self, name: &'static str, color: Hsla, _: &App) -> Div {
        h_flex()
            .gap_1p5()
            .flex_wrap()
            .child(div().text_xs().font_weight(FontWeight::MEDIUM).text_color(color).child(name))
    }

    /// Keep what was typed, so the field is free for the next one.
    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let new = self.typing(cx);
        self.terms.extend(new);
        self.editing = None;
        self.typed.update(cx, |t, cx| t.set_value("", window, cx));
        self.refilter(cx);
    }

    /// Back into the field, where Enter puts it back as it was.
    fn edit_term(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i >= self.terms.len() {
            return;
        }
        let mut t = self.terms.remove(i);
        let hide = t.how == Use::Hide;
        if !hide {
            t.hue.get_or_insert(i);
        }
        self.typed.update(cx, |f, cx| f.set_value(spell(&t.text), window, cx));
        self.editing = Some(t);
        self.set_hide(hide, window, cx);
    }

    fn add_term(&mut self, text: &str, how: Use, cx: &mut Context<Self>) {
        self.terms.retain(|t| !t.text.eq_ignore_ascii_case(text));
        self.terms.extend(Term::plain(text, how));
        self.refilter(cx);
    }

    /// What the logs that are not there yet are doing.
    fn searching(&self) -> Option<String> {
        if self.unlocking {
            return Some("Unlocking with your code".into());
        }
        let all = self.sources.iter().filter(|s| !self.hidden.contains(&s.id));
        let mut busy = all.filter_map(|s| self.status.get(&s.id).filter(|st| st.busy).map(|st| (s, st)));
        let (s, st) = busy.next()?;
        Some(match busy.count() {
            0 => format!("{}: {}", s.name, st.text),
            n => format!("{} and {n} more: {}", s.name, st.text),
        })
    }

    fn chips(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let k = skin(cx);
        self.sources
            .iter()
            .map(|s| {
                let off = self.hidden.contains(&s.id);
                let st = self.status.get(&s.id);
                let bad = st.is_some_and(|s| !s.ok);
                let tip: SharedString = st.map(|s| s.text.clone()).unwrap_or_default().into();
                let (id, this, src) = (s.id.clone(), cx.entity(), s.clone());
                h_flex()
                    .id(SharedString::from(s.id.clone()))
                    .gap_2()
                    .px_2()
                    .py_0p5()
                    .rounded_full()
                    .text_sm()
                    .cursor_pointer()
                    .border_1()
                    .border_color(if bad { k.bad.opacity(0.6) } else { k.border })
                    .when(off, |d| d.opacity(0.45))
                    .hover(|d| d.bg(k.raised))
                    .child(if bad {
                        icon(IconName::TriangleAlert).xsmall().text_color(k.bad).into_any_element()
                    } else if st.is_some_and(|s| s.busy) {
                        mood(format!("busy-{}", s.id), Mood::Busy, 0.9, cx)
                    } else {
                        div().size(rems(0.5)).rounded_full().bg(self.color(&s.id, cx)).into_any_element()
                    })
                    .child(s.name.clone())
                    .when(!tip.is_empty(), |d| d.tip(tip))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        match this.hidden.iter().position(|h| *h == id) {
                            Some(i) => drop(this.hidden.remove(i)),
                            None => this.hidden.push(id.clone()),
                        }
                        this.refilter(cx);
                    }))
                    .context_menu(move |m, _, _| {
                        let (a, b, s1, id) = (this.clone(), this.clone(), src.clone(), src.id.clone());
                        m.item(
                            PopupMenuItem::new("Edit")
                                .icon(icon(IconName::Pencil))
                                .on_click(move |_, w, cx| open_editor(a.clone(), Some(s1.clone()), w, cx)),
                        )
                        .item(
                            PopupMenuItem::new("Remove")
                                .icon(icon(IconName::X))
                                .on_click(move |_, _, cx| b.update(cx, |b, cx| b.remove(&id, cx))),
                        )
                    })
                    .into_any_element()
            })
            .collect()
    }
}

impl Drop for LogsView {
    fn drop(&mut self) {
        self.tasks.values().for_each(|t| t.abort());
    }
}

impl Render for LogsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.let_go();
        let k = skin(cx);
        let me = cx.entity();
        let add = |id: &'static str| {
            let me = me.clone();
            Button::new(id)
                .icon(icon(IconName::Plus))
                .label("Add log")
                .on_click(move |_, w, cx| open_editor(me.clone(), None, w, cx))
        };
        let lent = lenders(&self.sources, cx);
        if self.sources.is_empty() {
            return empty(IconName::ScrollText, "Watch a log file, a folder or CloudWatch", cx)
                .child(add("first").primary())
                .when(!lent.is_empty(), |d| {
                    let b = Button::new("lend")
                        .icon(icon(IconName::ScrollText))
                        .label("Use those of another request");
                    d.child(self.lending(b.dropdown_caret(true), lent, cx))
                })
                .into_any_element();
        }
        let count: usize = self.shown.iter().map(|c| c.rows.len()).sum();
        let level = |l: Option<Level>, name: &'static str| (l, SharedString::from(name));
        let (this, typer, asks) = (me.clone(), me.clone(), me.clone());
        let searching = self.searching();
        let locked = self.sources.iter().find(|s| self.status.get(&s.id).is_some_and(|s| s.mfa)).cloned();
        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .children(self.chips(cx))
                    .when_some(locked, |d, s| {
                        d.child(
                            Button::new("mfa")
                                .primary()
                                .small()
                                .icon(icon(IconName::KeyRound))
                                .label(if self.unlocking { "Unlocking" } else { "Enter MFA code" })
                                .loading(self.unlocking)
                                .on_click(move |_, w, cx| ask_code(s.clone(), asks.clone(), w, cx)),
                        )
                    })
                    .child(add("more").ghost().small())
                    .when(!lent.is_empty(), |d| {
                        let b = Button::new("lend").ghost().small().label("From a request");
                        d.child(self.lending(b.dropdown_caret(true), lent, cx))
                    }),
            )
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w(rems(18.))
                            .gap_2()
                            .child(segmented(
                                "show-hide",
                                [(false, "Show".into()), (true, "Hide".into())],
                                self.hide,
                                cx,
                                move |v, w, cx| typer.update(cx, |this, cx| this.set_hide(v, w, cx)),
                            ))
                            .child(
                                div()
                                    .id("filter")
                                    .flex_1()
                                    .min_w_0()
                                    .tip("Any text, spaces included, or /a pattern/")
                                    .child(
                                        entry(&self.typed).small().cleanable(true).prefix(
                                            icon(if self.hide {
                                                IconName::EyeOff
                                            } else {
                                                IconName::ListFilter
                                            })
                                            .xsmall()
                                            .text_color(if self.hide { k.bad } else { k.muted }),
                                        ),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("levels")
                            .tip("Right click to choose what counts")
                            .child(segmented(
                                "level",
                                [
                                    level(None, "All"),
                                    level(Some(Level::Warn), "Warnings"),
                                    level(Some(Level::Error), "Errors"),
                                ],
                                self.filter.level,
                                cx,
                                move |v, _, cx| {
                                    this.update(cx, |this, cx| {
                                        this.filter.level = v;
                                        this.refilter(cx);
                                    })
                                },
                            ))
                            .context_menu(|m, _, _| {
                                m.item(
                                    PopupMenuItem::new("Edit error words")
                                        .icon(icon(IconName::Pencil))
                                        .on_click(|_, w, cx| ask_words(true, w, cx)),
                                )
                                .item(
                                    PopupMenuItem::new("Edit warning words")
                                        .icon(icon(IconName::Pencil))
                                        .on_click(|_, w, cx| ask_words(false, w, cx)),
                                )
                                .separator()
                                .item(
                                    PopupMenuItem::new("Use the usual words").on_click(|_, _, cx| {
                                        crate::settings_view::edit(cx, |s| {
                                            (s.error_words, s.warn_words) = Default::default();
                                        })
                                    }),
                                )
                            }),
                    )
                    .when(self.sources.len() > 1, |d| {
                        d.child(
                            tool("split", IconName::Columns2, "One column per log")
                                .selected(self.split)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.split ^= true;
                                    this.refilter(cx);
                                })),
                        )
                    })
                    .child(
                        tool("stick", IconName::ArrowUpToLine, "Stay at the newest line")
                            .selected(self.stick)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.stick ^= true;
                                this.touch.follow = false;
                                this.refilter(cx);
                            })),
                    )
                    .child(
                        tool("table", IconName::Table, "Show as a table")
                            .selected(self.table)
                            .on_click(cx.listener(|this, _, w, cx| this.set_table(!this.table, w, cx))),
                    )
                    .when(self.table, |d| {
                        d.child(
                            tool("columns-choose", IconName::ListPlus, "Choose columns")
                                .selected(self.chooser.is_some())
                                .on_click(cx.listener(|this, _, w, cx| match this.chooser {
                                    Some(_) => this.done_choosing(w, cx),
                                    None => this.choose(None, w, cx),
                                })),
                        )
                    })
                    .child(self.refresher(cx))
                    .child(
                        tool(
                            "pause",
                            if self.paused { IconName::Play } else { IconName::Pause },
                            if self.paused { "Resume" } else { "Pause" },
                        )
                        .selected(self.paused)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.paused ^= true;
                            if !this.paused {
                                let held = std::mem::take(&mut this.held);
                                this.push(held, cx);
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        tool("save-logs", IconName::Save, "Save these logs with their filter")
                            .on_click(cx.listener(|this, _, w, cx| this.save_as(w, cx))),
                    )
                    .child(self.click_menu(cx))
                    .child(
                        tool("collapse", IconName::ChevronsDownUp, "Collapse all")
                            .disabled(!self.any_open())
                            .on_click(cx.listener(|this, _, _, cx| this.collapse_all(cx))),
                    )
                    .child(
                        tool("copy", IconName::Copy, "Copy shown lines")
                            .on_click(cx.listener(|this, _, w, cx| copy(this.visible_text(), "Log", w, cx))),
                    )
                    .child(tool("clear", IconName::Trash, "Clear the view").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.lines.clear();
                            this.held.clear();
                            this.forget();
                            this.refilter(cx);
                        },
                    ))),
            )
            .child(
                h_flex()
                    .gap_x_4()
                    .gap_y_1p5()
                    .flex_wrap()
                    .children(self.follow_chip(cx))
                    .children(self.terms(cx))
                    .when_some(searching.clone().filter(|_| count > 0), |d, what| {
                        d.child(
                            h_flex()
                                .id("searching")
                                .gap_2()
                                .text_xs()
                                .text_color(k.muted)
                                .child(mood("searching", Mood::Busy, 1.2, cx))
                                .child(what)
                                .test_support(),
                        )
                    })
                    .when(
                        count < self.lines.len()
                            && (!self.filter.terms.is_empty() || self.filter.must.is_some()),
                        |d| {
                            let n = format!("{count} of {} lines", self.lines.len());
                            d.child(div().text_xs().text_color(k.muted).child(n))
                        },
                    ),
            )
            .children(self.chooser_panel(cx))
            .child(if count == 0 {
                let held = if self.paused && !self.held.is_empty() {
                    format!("Paused, {} new lines waiting", self.held.len())
                } else if let Some(what) = searching.clone() {
                    what
                } else if self.lines.is_empty() {
                    let why = self.status.values().find(|s| !s.ok).map(|s| s.text.clone());
                    why.unwrap_or_else(|| {
                        let answered = self.sources.iter().all(|s| self.status.contains_key(&s.id));
                        if answered { "Waiting for new lines" } else { "Opening the logs" }.into()
                    })
                } else if let Some(f) = self.followed() {
                    format!("No line with {} {} yet", short_name(&f.name), clip(&f.value))
                } else {
                    "Nothing matches the filter".into()
                };
                let bad = searching.is_none() && self.status.values().any(|s| !s.ok);
                let waiting = self.lines.is_empty() || searching.is_some();
                let look = match (waiting, self.paused) {
                    (true, false) => Some(if bad { Mood::Sad } else { Mood::Busy }),
                    _ => None,
                };
                let picture = match look {
                    Some(m) => v_flex()
                        .size_full()
                        .items_center()
                        .justify_center()
                        .gap_3()
                        .child(mood("log-lines", m, 5., cx))
                        .child(
                            div()
                                .max_w(rems(44.))
                                .px_4()
                                .text_sm()
                                .text_center()
                                .text_color(k.muted)
                                .child(held),
                        ),
                    None => empty(IconName::ScrollText, held, cx).when(self.filter.must.is_some(), |d| {
                        d.child(
                            Button::new("all")
                                .small()
                                .label("Show all lines")
                                .on_click(cx.listener(|this, _, _, cx| this.show_all(cx))),
                        )
                    }),
                };
                div().id("no-lines").flex_1().min_h_0().child(picture).test_support().into_any_element()
            } else {
                self.columns(window, cx)
            })
            .into_any_element()
    }
}

/// The end of `data.referenceId`.
fn short_name(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

fn chosen_words(cx: &App) -> (String, String) {
    let s = settings(cx);
    (s.error_words.clone(), s.warn_words.clone())
}

/// Change the words for errors, or for warnings.
fn ask_words(errors: bool, window: &mut Window, cx: &mut App) {
    let (error, warn) = chosen_words(cx);
    let (title, now, usual) = match errors {
        true => ("Words that mean an error", error, ERROR_WORDS),
        false => ("Words that mean a warning", warn, WARN_WORDS),
    };
    let now = if now.is_empty() { usual.to_owned() } else { now };
    ask_for(title, &now, "Words split by commas, * for any ending", "Save", window, cx, move |v, _, cx| {
        // The usual ones are not kept, so they can grow with api-er.
        let v = if v == usual { String::new() } else { v };
        crate::settings_view::edit(cx, |s| if errors { s.error_words = v } else { s.warn_words = v });
    });
}

/// What a chip says, with control characters by name.
fn clip_chip(text: &str) -> String {
    Shown::of(text).text
}

/// A value that fits a chip.
fn clip(value: &str) -> String {
    let short: String = value.chars().take(40).collect();
    if short.len() < value.len() { format!("{short}…") } else { short }
}

/// Ask for the code from the person's authenticator app. The logs carry on by themselves.
fn ask_code(s: LogSource, view: Entity<LogsView>, window: &mut Window, cx: &mut App) {
    let LogKind::CloudWatch { profile, region, .. } = s.kind else { return };
    ask_for(
        "MFA code",
        "",
        "6 digits from your authenticator app",
        "Unlock",
        window,
        cx,
        move |code, w, cx| {
            let (profile, region, view) = (profile.clone(), region.clone(), view.clone());
            let busy = move |on: bool, view: &Entity<LogsView>, cx: &mut App| {
                view.update(cx, |v, cx| {
                    v.unlocking = on;
                    cx.notify();
                })
            };
            busy(true, &view, cx);
            let task = RT.spawn(async move { cloudwatch::unlock(&profile, &region, &code).await });
            w.spawn(cx, async move |cx| {
                let r = task.await;
                let _ = cx.update(|w, cx| {
                    busy(false, &view, cx);
                    match r {
                        Ok(Ok(())) => {
                            state(cx).update(cx, |s, cx| s.save_aws(cx));
                            toast_ok("Unlocked for 12 hours", w, cx)
                        }
                        Ok(Err(e)) => toast_err(format!("{e:#}"), w, cx),
                        Err(e) => toast_err(e.to_string(), w, cx),
                    }
                });
            })
            .detach();
        },
    );
}

// ---- add / edit dialog ----------------------------------------------------------

struct SourceForm {
    id: Id,
    cloud: bool,
    name: Entity<InputState>,
    path: Entity<InputState>,
    pattern: Entity<InputState>,
    profile: String,
    profiles: Vec<(String, String)>,
    region: Entity<InputState>,
    find: Entity<InputState>,
    groups: Vec<String>,
    /// Every log group of the account, once asked for.
    found: Option<Vec<String>>,
    live: bool,
    query: Entity<EditorState>,
    minutes: Entity<InputState>,
    /// What a query covers.
    span: Span,
    busy: bool,
    error: Option<String>,
    /// The account wants an MFA code first.
    mfa: bool,
    code: Entity<InputState>,
    /// The field that wants the keyboard once it is drawn.
    next: Option<Entity<InputState>>,
    _typed: [Subscription; 2],
}

const DEFAULT_QUERY: &str =
    "fields @timestamp, @message\n| filter @message like /ERROR/\n| sort @timestamp desc\n| limit 200";

fn open_editor(view: Entity<LogsView>, s: Option<LogSource>, window: &mut Window, cx: &mut App) {
    let title = if s.is_some() { "Edit log" } else { "Add log" };
    let form = cx.new(|cx| SourceForm::new(s, window, cx));
    window.open_dialog(cx, move |d, _, cx| {
        let (f, v) = (form.clone(), view.clone());
        // A query has long lines.
        let wide = form.read(cx).cloud && !form.read(cx).live;
        d.title(title)
            .w(px(if wide { 760. } else { 560. }))
            .child(form.clone())
            .footer(
                DialogFooter::new()
                    .child(DialogAction::new().child(Button::new("ok").primary().label("Watch"))),
            )
            .on_ok(move |_, _, cx| {
                let r = f.update(cx, |f, cx| f.build(cx));
                match r {
                    Some(all) => {
                        v.update(cx, |v, cx| all.into_iter().for_each(|s| v.put(s, cx)));
                        true
                    }
                    None => false,
                }
            })
    });
}

impl SourceForm {
    fn new(s: Option<LogSource>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (id, name) =
            s.as_ref().map(|s| (s.id.clone(), s.name.clone())).unwrap_or((new_id(), String::new()));
        let mut path = String::new();
        let mut pattern = "*.log;*.txt".to_owned();
        let (mut profile, mut region, mut groups, mut query, mut minutes, mut cloud) =
            (String::new(), String::new(), vec![], String::new(), 15, false);
        let mut between = None;
        match s.map(|s| s.kind) {
            Some(LogKind::Local { path: p, pattern: q }) => (path, pattern) = (p, q),
            Some(LogKind::CloudWatch {
                profile: a,
                region: b,
                groups: c,
                query: d,
                minutes: e,
                between: f,
            }) => {
                (profile, region, groups, query, minutes, between, cloud) = (a, b, c, d, e, f, true);
            }
            None => {}
        }
        let profiles = cloudwatch::profiles();
        if profile.is_empty()
            && let Some((n, r)) = profiles.iter().find(|p| p.0 == "default").or(profiles.first())
        {
            profile = n.clone();
            region = r.clone();
        }
        let live = query.trim().is_empty();
        let find = input("", "Search log groups", window, cx);
        // The list follows what is typed.
        let query = suggest::query(if live { DEFAULT_QUERY } else { &query }, window, cx);
        // And the box for the query its number of lines.
        let _typed = [cx.observe(&find, |_, _, cx| cx.notify()), cx.observe(&query, |_, _, cx| cx.notify())];
        Self {
            id,
            cloud,
            name: input(&name, "Name (optional)", window, cx),
            path: input(&path, "C:\\logs\\my-app or a single file", window, cx),
            pattern: input(&pattern, "*.log;*.txt", window, cx),
            profile,
            profiles,
            region: input(&region, "ap-southeast-1", window, cx),
            find,
            groups,
            found: None,
            live,
            query,
            minutes: input(&minutes.to_string(), "15", window, cx),
            span: between.map_or(Span::Last(minutes.max(1)), |(a, b)| Span::Between(a, b)),
            busy: false,
            error: None,
            mfa: false,
            code: input("", "6 digits", window, cx),
            next: None,
            _typed,
        }
    }

    /// What to watch. Each log group is a log of its own, with its colour and column. Only a
    /// query stays one, because it may count or sort over all its groups.
    fn build(&mut self, cx: &mut Context<Self>) -> Option<Vec<LogSource>> {
        let get = |e: &Entity<InputState>, cx: &App| e.read(cx).value().trim().to_owned();
        let mut name = get(&self.name, cx);
        let short = |group: &String| group.rsplit('/').next().unwrap_or(group).to_owned();
        let kind = if self.cloud {
            if self.groups.is_empty() {
                self.error = Some("Choose at least one log group".into());
                cx.notify();
                return None;
            }
            let query = if self.live { String::new() } else { self.query.read(cx).value().to_string() };
            let typed = get(&self.minutes, cx).parse().unwrap_or(15);
            let (minutes, between) = match self.span {
                _ if self.live => (typed, None),
                Span::Last(m) => (m, None),
                Span::Between(a, b) => (typed, Some((a, b))),
            };
            let kind = |groups: &[String]| LogKind::CloudWatch {
                profile: self.profile.clone(),
                region: get(&self.region, cx),
                groups: groups.to_vec(),
                query: query.clone(),
                minutes,
                between,
            };
            let first = short(&self.groups[0]);
            let more = self.groups.len() - 1;
            if more > 0 && query.trim().is_empty() {
                // The log being edited goes on as the first of them, named after its group again.
                if name == first {
                    name.clear();
                }
                let log = |(i, g): (usize, &String)| LogSource {
                    id: if i == 0 { self.id.clone() } else { new_id() },
                    name: if name.is_empty() { short(g) } else { format!("{name}: {}", short(g)) },
                    kind: kind(std::slice::from_ref(g)),
                };
                return Some(self.groups.iter().enumerate().map(log).collect());
            }
            if name.is_empty() {
                name = if more > 0 { format!("{first} +{more}") } else { first };
            }
            kind(&self.groups)
        } else {
            let path = get(&self.path, cx).trim_matches('"').to_owned();
            if path.is_empty() {
                self.error = Some("Choose a file or folder".into());
                cx.notify();
                return None;
            }
            if name.is_empty() {
                name = path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("Log").into();
            }
            LogKind::Local { path, pattern: get(&self.pattern, cx) }
        };
        Some(vec![LogSource { id: self.id.clone(), name, kind }])
    }

    fn unlock(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let get = |e: &Entity<InputState>| e.read(cx).value().to_string();
        let (profile, region, code) = (self.profile.clone(), get(&self.region), get(&self.code));
        let task = RT.spawn(async move { cloudwatch::unlock(&profile, &region, &code).await });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match r {
                    Ok(Ok(())) => {
                        this.mfa = false;
                        this.next = Some(this.find.clone());
                        state(cx).update(cx, |s, cx| s.save_aws(cx));
                        this.search(cx);
                    }
                    Ok(Err(e)) => {
                        this.error = Some(format!("{e:#}"));
                        this.next = Some(this.code.clone());
                    }
                    Err(e) => this.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Tick a log group or take it back, ready to look for the next one.
    fn tick(&mut self, group: String, window: &mut Window, cx: &mut Context<Self>) {
        match self.groups.iter().position(|x| *x == group) {
            Some(i) => drop(self.groups.remove(i)),
            None => {
                self.groups.push(group);
                self.find.update(cx, |f, cx| f.set_value("", window, cx));
            }
        }
        self.next = Some(self.find.clone());
        cx.notify();
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let (profile, region) = (self.profile.clone(), self.region.read(cx).value().to_string());
        let task = RT.spawn(async move { cloudwatch::Client::new(&profile, &region).await?.groups().await });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match r {
                    Ok(Ok(g)) => this.found = Some(g),
                    Ok(Err(e)) => {
                        this.mfa = cloudwatch::wants_mfa(&e);
                        if this.mfa {
                            this.next = Some(this.code.clone());
                        }
                        this.error = Some(format!("{e:#}"));
                    }
                    Err(e) => this.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// A field in which Enter does something of its own instead of closing the dialog.
fn enters(
    e: &Entity<InputState>,
    cx: &mut Context<SourceForm>,
    on: fn(&mut SourceForm, &mut Context<SourceForm>),
) -> Div {
    div().flex_1().min_w_0().child(entry(e)).capture_action(cx.listener(move |this, _: &Enter, _, cx| {
        cx.stop_propagation();
        on(this, cx);
    }))
}

/// More log groups than this are not drawn at once.
const SHOWN: usize = 200;

impl SourceForm {
    /// As high as the query needs, within reason.
    fn query_height(&self, window: &Window, cx: &App) -> Pixels {
        let q = self.query.read(cx);
        let line = q.cursor_layout().map_or(window.rem_size() * 1.35, |c| c.1);
        let rows = q.display_map().wrap_row_count().max(q.text().lines_len());
        let most = window.viewport_size().height * 0.4;
        (line * (rows as f32 + 1.) + px(16.)).clamp(line * 7., most.max(line * 7.))
    }
}

impl Render for SourceForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(e) = self.next.take() {
            e.update(cx, |e, cx| e.select_all(window, cx));
            e.focus_handle(cx).focus(window, cx);
        }
        let high = self.query_height(window, cx);
        let k = skin(cx);
        let this = cx.entity();
        let row = |label: &'static str, el: AnyElement| {
            h_flex()
                .gap_3()
                .items_start()
                .child(div().w(rems(5.5)).pt_1p5().flex_none().text_sm().text_color(k.muted).child(label))
                .child(div().flex_1().min_w_0().child(el))
        };
        let t = this.clone();
        let base = v_flex()
            .gap_3()
            .child(h_flex().child(segmented(
                "kind",
                [(false, "This computer".into()), (true, "AWS CloudWatch".into())],
                self.cloud,
                cx,
                move |v, _, cx| {
                    t.update(cx, |t, cx| {
                        t.cloud = v;
                        t.error = None;
                        cx.notify();
                    })
                },
            )))
            .child(row("Name", entry(&self.name).into_any_element()));
        let base =
            if !self.cloud {
                let browse = |id: &'static str, i, tip: &'static str, what| {
                    tool(id, i, tip).on_click(cx.listener(move |this, _, w, cx| {
                        let p = this.path.clone();
                        pick(what, w, cx, move |f, w, cx| {
                            if let Some(f) = f.first() {
                                let f = f.display().to_string();
                                p.update(cx, |p, cx| p.replace_all(f, w, cx));
                            }
                        })
                    }))
                };
                base.child(row(
                    "Where",
                    h_flex()
                        .gap_1()
                        .child(entry(&self.path))
                        .child(browse("dir", IconName::FolderOpen, "Choose folder", PickWhat::Folder))
                        .child(browse("file", IconName::File, "Choose file", PickWhat::Files))
                        .into_any_element(),
                ))
                .child(row("Files", entry(&self.pattern).into_any_element()))
            } else {
                let (t, profiles) = (this.clone(), self.profiles.clone());
                let profile = Button::new("profile")
                    .outline()
                    .label(if self.profile.is_empty() {
                        "No AWS profile found".to_owned()
                    } else {
                        self.profile.clone()
                    })
                    .dropdown_caret(true)
                    .dropdown_menu(move |mut m, _, _| {
                        m = m.max_h(px(320.)).scrollable(true);
                        for (n, r) in profiles.clone() {
                            let t = t.clone();
                            m = m.item(PopupMenuItem::new(n.clone()).on_click(move |_, w, cx| {
                                t.update(cx, |t, cx| {
                                    t.profile = n.clone();
                                    if !r.is_empty() {
                                        t.region.update(cx, |i, cx| i.set_value(r.clone(), w, cx));
                                    }
                                    t.found = None;
                                    (t.mfa, t.error) = (false, None);
                                    t.code.update(cx, |i, cx| i.set_value("", w, cx));
                                    cx.notify();
                                })
                            }));
                        }
                        m
                    });
                let hits =
                    cloudwatch::matching(self.found.as_deref().unwrap_or(&[]), &self.find.read(cx).value());
                let note = match (&self.found, hits.len()) {
                    (Some(all), 0) if all.is_empty() => {
                        Some("This account has no log groups in this region".into())
                    }
                    (Some(_), 0) => Some("No log group matches".into()),
                    (_, n) if n > SHOWN => Some(format!("{} more. Type a part of the name", n - SHOWN)),
                    _ => None,
                };
                let mut list: Vec<String> = self.groups.clone();
                list.extend(hits.into_iter().take(SHOWN).filter(|g| !self.groups.contains(g)).cloned());
                let t = this.clone();
                base.child(row(
                    "Account",
                    h_flex()
                        .gap_2()
                        .child(profile)
                        .child(enters(&self.region, cx, Self::search).max_w(rems(11.)))
                        .into_any_element(),
                ))
                .when(self.mfa, |d| {
                    d.child(row(
                        "MFA code",
                        h_flex()
                            .gap_2()
                            .child(enters(&self.code, cx, Self::unlock).max_w(rems(8.)))
                            .child(
                                Button::new("unlock")
                                    .primary()
                                    .label("Unlock")
                                    .loading(self.busy)
                                    .on_click(cx.listener(|this, _, _, cx| this.unlock(cx))),
                            )
                            .into_any_element(),
                    ))
                })
                .child(row(
                    "Log groups",
                    v_flex()
                        .gap_1()
                        .child(
                            h_flex().gap_2().child(enters(&self.find, cx, Self::search)).child(
                                Button::new("find")
                                    .label("Find")
                                    .loading(self.busy)
                                    .on_click(cx.listener(|this, _, _, cx| this.search(cx))),
                            ),
                        )
                        .when(self.busy && self.found.is_none(), |d| {
                            d.child(
                                h_flex().gap_3().py_2().child(mood("log-groups", Mood::Busy, 2., cx)).child(
                                    div().text_sm().text_color(k.muted).child("Looking for log groups"),
                                ),
                            )
                        })
                        .child(v_flex().id("groups").max_h(rems(10.)).overflow_y_scrollbar().children(
                            list.into_iter().enumerate().map(|(i, g)| {
                                let on = self.groups.contains(&g);
                                h_flex()
                                    .id(i)
                                    .gap_2()
                                    .px_2()
                                    .py_1()
                                    .rounded(px(6.))
                                    .text_sm()
                                    .cursor_pointer()
                                    .hover(|d| d.bg(k.raised))
                                    .child(
                                        icon(if on { IconName::Check } else { IconName::Plus })
                                            .xsmall()
                                            .text_color(if on { k.good } else { k.muted }),
                                    )
                                    .child(div().truncate().child(g.clone()))
                                    .on_click(cx.listener(move |this, _, w, cx| this.tick(g.clone(), w, cx)))
                            }),
                        ))
                        .children(note.map(|n: String| div().text_sm().text_color(k.muted).child(n)))
                        .into_any_element(),
                ))
                .child(row(
                    "Show",
                    h_flex()
                        .gap_3()
                        .child(segmented(
                            "live",
                            [(true, "Live tail".into()), (false, "Insights query".into())],
                            self.live,
                            cx,
                            move |v, _, cx| {
                                t.update(cx, |t, cx| {
                                    t.live = v;
                                    cx.notify();
                                })
                            },
                        ))
                        .map(|d| {
                            if self.live {
                                return d
                                    .child(div().text_sm().text_color(k.muted).child("last"))
                                    .child(div().w(rems(4.)).child(entry(&self.minutes).small()))
                                    .child(div().text_sm().text_color(k.muted).child("minutes"));
                            }
                            let form = this.clone();
                            d.child(
                                Button::new("form-range")
                                    .outline()
                                    .icon(icon(IconName::CalendarClock))
                                    .label(self.span.label())
                                    .dropdown_caret(true)
                                    .dropdown(move |spot, w, cx| {
                                        let (now, form) = (form.read(cx).span, form.clone());
                                        let offer = range_picker::Offer {
                                            now: Some(now),
                                            refresh: false,
                                            reset: false,
                                            note: None,
                                        };
                                        let on = move |s: Option<Span>, _: &mut Window, cx: &mut App| {
                                            form.update(cx, |f, cx| {
                                                f.span = s.unwrap_or(f.span);
                                                cx.notify();
                                            })
                                        };
                                        range_picker::open(spot, offer, on, w, cx)
                                    }),
                            )
                        })
                        .into_any_element(),
                ))
                .when(!self.live, |d| {
                    d.child(row(
                        "Query",
                        div()
                            .id("query")
                            .test_support()
                            .h(high)
                            .child(suggest::code(&self.query, cx))
                            .into_any_element(),
                    ))
                    .child(row(
                        "",
                        div()
                            .text_xs()
                            .text_color(k.muted)
                            .child("Runs at most every 30 seconds while open. AWS charges per GB scanned.")
                            .into_any_element(),
                    ))
                })
            };
        base.when_some(self.error.clone(), |d, e| d.child(div().text_sm().text_color(k.bad).child(e)))
    }
}

#[cfg(test)]
mod tests {
    use super::{LogsView, SourceForm, Use};
    use api_er_core::logs::{Chip, Every, Level, LogEvent, LogLine, Look, Term};
    use api_er_core::store::LineClick;
    use api_er_core::{Collection, Follow, Item, LogKind, LogSource, Request, Response};
    use gpui_kit::base::{Root, ScrollbarHandle as _};
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
    use gpui_kit::{AppContext as _, Context, Focusable as _, TestAppContext, point, px, size};

    #[gpui_kit::test]
    fn long_logs_scroll_both_ways(cx: &mut TestAppContext) {
        crate::window_tests::open("logs-scroll", cx);
        let mut view = None;
        let w = cx.open_window(size(px(700.), px(500.)), |window, cx| {
            let kind = LogKind::Local { path: "no such file".into(), pattern: String::new() };
            let source = LogSource { id: "s".into(), name: "s".into(), kind };
            let v = cx.new(|cx| LogsView::new(vec![source], window, cx));
            view = Some(v.clone());
            Root::new(v, window, cx)
        });
        let view = view.unwrap();
        let lines = |from: usize| -> Vec<LogLine> {
            let line = |i: usize| LogLine {
                source: "s".into(),
                origin: "a.log".into(),
                at: chrono::Local::now(),
                level: Level::Info,
                // Only one of them is long, and it is not the first.
                text: if i == 50 { "word ".repeat(100) } else { format!("line {i}") },
            };
            (from..from + 100).map(line).collect()
        };
        cx.update_window(w.into(), |_, window, cx| {
            view.update(cx, |v, cx| v.push(lines(0), cx));
            window.render_frame(cx);
            window.render_frame(cx);
            let grip = view.read(cx).scroll[0].clone();
            let (all, seen) = (grip.content_size(), grip.viewport_bounds());
            assert!(all.width > seen.size.width * 2., "{all:?} in {seen:?}");
            assert!(all.height > seen.size.height * 2., "{all:?} in {seen:?}");
            assert_eq!(grip.offset().y, px(0.));
            let top = |v: &LogsView| v.lines[v.shown[0].rows[0]].text.clone();
            assert_eq!(top(view.read(cx)), "line 99");

            // Take the lower bar at its left end and pull.
            let at = point(seen.left() + px(20.), seen.bottom() + super::BAR / 2.);
            window.drag(at, at + point(px(100.), px(0.)), cx);
            window.render_frame(cx);
            assert!(grip.offset().x < px(-50.), "{:?}", grip.offset());
            assert!(view.read(cx).stick, "sideways still follows");

            // The other one sits at its upper end.
            let at = point(seen.right() + super::BAR / 2., seen.top() + px(10.));
            window.drag(at, at + point(px(0.), px(100.)), cx);
            window.render_frame(cx);
            assert!(!view.read(cx).stick);
            let reading = |v: &LogsView| v.tops().unwrap()[0].0.text.clone();
            let line = reading(view.read(cx));
            assert_ne!(line, "line 99");
            view.update(cx, |v, cx| {
                v.push(lines(100), cx);
                v.push(lines(200), cx);
            });
            assert_eq!(top(view.read(cx)), "line 299");
            window.render_frame(cx);
            assert_eq!(reading(view.read(cx)), line, "new lines leave the reader alone");
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn lines_open_in_place_and_are_text(cx: &mut TestAppContext) {
        crate::window_tests::open("logs-text", cx);
        cx.update(|cx| crate::settings_view::edit(cx, |s| s.animations = false));
        let mut view = None;
        let w = cx.open_window(size(px(700.), px(500.)), |window, cx| {
            let kind = LogKind::Local { path: "no such file".into(), pattern: String::new() };
            let source = LogSource { id: "s".into(), name: "s".into(), kind };
            let v = cx.new(|cx| LogsView::new(vec![source], window, cx));
            view = Some(v.clone());
            Root::new(v, window, cx)
        });
        let view = view.unwrap();
        cx.update_window(w.into(), |_, window, cx| {
            let start = chrono::Local::now();
            let line = |i: usize| LogLine {
                source: "s".into(),
                origin: "a.log".into(),
                at: start + chrono::Duration::seconds(i as i64),
                level: Level::Info,
                text: if i == 98 { "long ".repeat(100) } else { format!("alpha beta {i}") },
            };
            view.update(cx, |v, cx| v.push((0..100).map(line).collect(), cx));
            for _ in 0..3 {
                window.render_frame(cx);
            }
            let rows = |v: &LogsView| v.shown[0].rows.len();
            let high = |v: &LogsView, row: usize| v.shown[0].sizes[row].height;
            let at = |w: &gpui_kit::Window, row: usize, x: f32| {
                let b = w.within_row(row);
                point(b.left() + px(x), b.top() + px(8.))
            };
            // A click opens the long one where it is, wrapped, and holds the view.
            let click = |p, w: &mut gpui_kit::Window, cx: &mut gpui_kit::App| {
                w.pointer_down(p, gpui_kit::MouseButton::Left, cx);
                w.pointer_up(p, gpui_kit::MouseButton::Left, cx);
                w.render_frame(cx);
                w.render_frame(cx);
            };
            let below = at(window, 2, 0.).y;
            click(at(window, 1, 100.), window, cx);
            assert!(high(view.read(cx), 1) > high(view.read(cx), 0) * 4.);
            assert!(at(window, 2, 0.).y > below + px(50.));
            assert!(!view.read(cx).stick);
            // A click into its text is not one on its head, which closes it.
            click(at(window, 1, 100.) + point(px(0.), px(50.)), window, cx);
            assert!(high(view.read(cx), 1) > high(view.read(cx), 0) * 4.);
            click(at(window, 1, 100.), window, cx);
            assert_eq!(high(view.read(cx), 1), high(view.read(cx), 0));
            assert!(view.read(cx).stick, "nothing is open, so it follows again");

            // All at once, from the toolbar. Further down, the line on top stays there.
            view.update(cx, |v, cx| [1, 3].into_iter().for_each(|row| v.toggle(0, row, cx)));
            (0..2).for_each(|_| window.render_frame(cx));
            assert!(high(view.read(cx), 3) > high(view.read(cx), 0));
            window.click("collapse", cx);
            (0..2).for_each(|_| window.render_frame(cx));
            assert!(!view.read(cx).any_open() && view.read(cx).stick);
            assert_eq!(high(view.read(cx), 1), high(view.read(cx), 0));
            view.update(cx, |v, cx| {
                v.toggle(0, 1, cx);
                v.toggle(0, 45, cx);
            });
            (0..2).for_each(|_| window.render_frame(cx));
            view.update(cx, |v, _| {
                let y = super::above(&v.shown[0].sizes, 40);
                v.scroll[0].list.base_handle().set_offset(point(px(0.), -y));
            });
            window.render_frame(cx);
            let was = at(window, 40, 0.).y;
            window.click("collapse", cx);
            (0..2).for_each(|_| window.render_frame(cx));
            assert!((at(window, 40, 0.).y - was).abs() < px(1.));
            assert_eq!(high(view.read(cx), 45), high(view.read(cx), 0));
            view.update(cx, |v, cx| {
                v.stick = true;
                v.refilter(cx);
            });
            (0..2).for_each(|_| window.render_frame(cx));

            // A click can also do nothing, or open a popup.
            crate::settings_view::edit(cx, |s| s.log_click = LineClick::Select);
            click(at(window, 6, 100.), window, cx);
            assert!(!view.read(cx).any_open() && !window.has_active_dialog(cx));
            crate::settings_view::edit(cx, |s| s.log_click = LineClick::Popup);
            click(at(window, 6, 100.), window, cx);
            assert!(!view.read(cx).any_open() && window.has_active_dialog(cx));
            window.close_dialog(cx);
            (0..2).for_each(|_| window.render_frame(cx));

            // From within one line to within another.
            window.drag(at(window, 4, 140.), at(window, 2, 140.), cx);
            window.render_frame(cx);
            let text = view.read(cx).selected_text().unwrap();
            let got: Vec<_> = text.lines().collect();
            assert_eq!((got.len(), got[1]), (3, "alpha beta 96"));
            assert!("alpha beta 97".ends_with(got[0]) && "alpha beta 95".starts_with(got[2]), "{text}");
            window.press("ctrl-c", cx);
            assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()), Some(text));
            // A double click takes a word, and that can be a filter.
            let word = at(window, 5, 100.);
            click(word, window, cx);
            window.press("escape", cx);

            // Several filters: typed ones and entered ones.
            let count = rows(view.read(cx));
            assert_eq!(count, 100);
            view.update(cx, |v, cx| {
                v.typed.update(cx, |t, cx| t.set_value("alpha", window, cx));
                v.enter(window, cx);
                v.hide = true;
                // Spaces do not cut it.
                v.typed.update(cx, |t, cx| t.set_value("beta 9", window, cx));
                v.enter(window, cx);
                v.hide = false;
            });
            assert_eq!((view.read(cx).terms.len(), rows(view.read(cx))), (2, 89));
            view.update(cx, |v, cx| v.add_term("beta 1", Use::Keep, cx));
            assert_eq!(rows(view.read(cx)), 11);
            view.update(cx, |v, cx| v.add_term("BETA 1", Use::Mark, cx));
            assert_eq!((view.read(cx).terms.len(), rows(view.read(cx))), (3, 89));
            view.update(cx, |v, cx| {
                v.terms.clear();
                v.refilter(cx);
            });
            window.render_frame(cx);
            window.render_frame(cx);

            // The wheel, pressed: the lines move on while the pointer rests below.
            let from = at(window, 3, 200.);
            window.pointer_down(from, gpui_kit::MouseButton::Middle, cx);
            window.pointer_up(from, gpui_kit::MouseButton::Middle, cx);
            window.pointer_move(from + point(px(0.), px(120.)), None, cx);
            for _ in 0..10 {
                window.render_frame(cx);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let gone = view.read(cx).scroll[0].offset().y;
            assert!(gone < px(-10.), "{gone:?}");
            click(from, window, cx);
            let rest = view.read(cx).scroll[0].offset().y;
            window.render_frame(cx);
            assert_eq!(view.read(cx).scroll[0].offset().y, rest);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn logs_look_as_they_were_left(cx: &mut TestAppContext) {
        crate::window_tests::open("logs-look", cx);
        let log = |name: &str| LogSource {
            id: name.into(),
            name: name.into(),
            kind: LogKind::Local { path: format!("no such {name}"), pattern: String::new() },
        };
        // Opens the logs of a request, does something and closes them.
        let visit =
            |of: &'static str, cx: &mut TestAppContext, f: &dyn Fn(&mut LogsView, &mut Context<LogsView>)| {
                let logs = vec![log("bar"), log("till")];
                let w = cx.open_window(size(px(900.), px(500.)), |window, cx| {
                    let v = cx.new(|cx| LogsView::new(logs, window, cx));
                    v.update(cx, |v, cx| {
                        v.recall(of, window, cx);
                        f(v, cx);
                        v.refilter(cx);
                    });
                    Root::new(v, window, cx)
                });
                cx.update_window(w.into(), |_, window, cx| {
                    window.render_frame(cx);
                    window.remove_window();
                })
                .unwrap();
                cx.run_until_parked();
            };
        visit("one", cx, &|v, cx| {
            assert!(v.terms.is_empty() && v.hidden.is_empty());
            v.hidden = vec!["till".into()];
            v.add_term("a /b/", Use::Hide, cx);
            v.terms.extend(["/c+/", "d"].into_iter().filter_map(|t| Term::typed(t, Use::Keep)));
            v.terms[2].on = false;
            (v.filter.any, v.filter.level, v.split, v.hide) = (true, Some(Level::Warn), true, true);
        });
        visit("two", cx, &|v, _| {
            assert!(v.terms.is_empty() && v.hidden.is_empty() && !v.split, "each request has its own")
        });
        // Read back from the disk, as after a restart.
        let kept: std::collections::HashMap<String, Look> =
            cx.update(|cx| crate::state::state(cx).read(cx).store.load("log_looks"));
        assert_eq!(kept.len(), 1);
        assert_eq!(kept["one"].chips.iter().map(|c| c.pattern).collect::<Vec<_>>(), [false, true, false]);
        visit("one", cx, &|v, _| {
            assert_eq!(v.hidden, ["till"]);
            let terms: Vec<_> = v.terms.iter().map(|t| (t.text.as_str(), t.how, t.on)).collect();
            assert_eq!(
                terms,
                [("a /b/", Use::Hide, true), ("/c+/", Use::Keep, true), ("d", Use::Keep, false)]
            );
            assert_eq!(
                (v.filter.any, v.filter.level, v.split, v.hide),
                (true, Some(Level::Warn), true, true)
            );
        });
    }

    #[gpui_kit::test]
    fn logs_come_from_another_request_too(cx: &mut TestAppContext) {
        crate::window_tests::open("logs-lend", cx);
        let log = |name: &str| LogSource {
            id: name.into(),
            name: name.into(),
            kind: LogKind::Local { path: format!("no such {name}"), pattern: String::new() },
        };
        let mut view = None;
        let w = cx.open_window(size(px(900.), px(500.)), |window, cx| {
            let v = cx.new(|cx| LogsView::new(vec![], window, cx));
            view = Some(v.clone());
            Root::new(v, window, cx)
        });
        let view = view.unwrap();
        let offered = |cx: &mut TestAppContext| {
            cx.update_window(w.into(), |_, window, cx| {
                window.render_frame(cx);
                window.try_find("lend").is_some()
            })
            .unwrap()
        };
        assert!(!offered(cx), "nobody has logs");
        cx.update(|cx| {
            let mut c = Collection::new("Shop");
            let r =
                Request { name: "Order".into(), logs: vec![log("bar"), log("till")], ..Default::default() };
            c.root.items.push(Item::Request(Box::new(r)));
            crate::state::state(cx).update(cx, |s, cx| s.add_collection(c, cx));
            view.update(cx, |_, cx| cx.notify());
        });
        assert!(offered(cx));
        cx.update(|cx| {
            let all = super::lenders(&[log("bar")], cx);
            assert_eq!((all.len(), all[0].name.as_str(), all[0].logs.len()), (1, "Shop / Order", 1));
            // As they were left there.
            let look = Look {
                off: vec!["till".into()],
                chips: Term::typed("health", Use::Hide).iter().map(Chip::from).collect(),
                ..Default::default()
            };
            let from = all[0].id.clone();
            crate::state::state(cx).update(cx, |s, cx| s.save_log_look(&from, look, cx));
            view.update(cx, |v, cx| {
                v.sources.push(log("bar"));
                v.borrow_logs(&from, &[log("bar"), log("till")], cx);
                let names: Vec<_> = v.sources.iter().map(|s| s.name.as_str()).collect();
                assert_eq!(names, ["bar", "till"]);
                assert_ne!(v.sources[1].id, "till", "a log of its own");
                assert_eq!(v.hidden, [v.sources[1].id.clone()]);
                assert_eq!(v.terms[0].how, Use::Hide);
            });
        });
        assert!(!offered(cx), "nothing new is left");
    }

    #[gpui_kit::test]
    fn shows_the_lines_of_the_last_answer(cx: &mut TestAppContext) {
        crate::window_tests::open("logs-follow", cx);
        let mut view = None;
        let w = cx.open_window(size(px(1000.), px(500.)), |window, cx| {
            let source = |id: &str| LogSource {
                id: id.into(),
                name: id.into(),
                kind: LogKind::Local { path: "no such file".into(), pattern: String::new() },
            };
            let v = cx.new(|cx| LogsView::new(vec![source("orders"), source("till")], window, cx));
            view = Some(v.clone());
            Root::new(v, window, cx)
        });
        let view = view.unwrap();
        cx.update_window(w.into(), |_, window, cx| {
            let line = |source: &str, text: &str| LogLine {
                source: source.into(),
                origin: "a.log".into(),
                at: chrono::Local::now(),
                level: Level::Info,
                text: text.into(),
            };
            let shown = |cx: &gpui_kit::App| {
                let v = view.read(cx);
                let texts = v.shown[0].rows.iter().map(|i| v.lines[*i].text.clone());
                let mut texts: Vec<_> = texts.collect();
                texts.sort();
                texts.join("|")
            };
            view.update(cx, |v, cx| {
                v.beside(Follow::Auto, cx);
                let lines = [
                    line("orders", "order CUP-000042 made"),
                    line("till", "paid CUP-000042"),
                    line("till", "GET /health table 7"),
                ];
                v.push(lines.into(), cx);
            });
            window.render_frame(cx);
            assert_eq!(shown(cx).matches('|').count(), 2, "nothing was sent yet");
            let answer = Response {
                body: br#"{"referenceId":"CUP-000042","table":7}"#.to_vec(),
                ..Default::default()
            };
            view.update(cx, |v, cx| v.answered(Some(&answer), cx));
            window.render_frame(cx);
            assert_eq!(shown(cx), "order CUP-000042 made|paid CUP-000042");
            assert!(window.try_find_by_label("referenceId CUP-000042").is_some());
            // Another value of the same answer, then none.
            view.update(cx, |v, cx| v.set_follow(Follow::Key("table".into()), cx));
            assert_eq!(shown(cx), "GET /health table 7");
            window.render_frame(cx);
            window.click("all-lines", cx);
            assert_eq!(shown(cx).matches('|').count(), 2);
            view.update(cx, |v, cx| v.answered(Some(&answer), cx));
            assert_eq!(shown(cx), "GET /health table 7", "the next answer is followed again");
            view.update(cx, |v, cx| v.set_follow(Follow::Off, cx));
            assert_eq!(shown(cx).matches('|').count(), 2);

            // Hiding, by the switch in front of the field.
            window.render_frame(cx);
            window.click(("show-hide", 1usize), cx);
            view.update(cx, |v, cx| {
                v.typed.update(cx, |t, cx| t.set_value("health", window, cx));
                v.enter(window, cx);
            });
            window.render_frame(cx);
            assert_eq!(shown(cx), "order CUP-000042 made|paid CUP-000042");
            assert!(window.try_find_by_label("Hide these lines instead").is_none());
            window.click(("flip", 0usize), cx);
            assert_eq!(shown(cx), "GET /health table 7");
            // Some words shown and others hidden, both at once.
            view.update(cx, |v, cx| {
                v.terms.clear();
                v.add_term("CUP-000042", Use::Keep, cx);
                v.add_term("health", Use::Keep, cx);
                v.filter.any = true;
                v.add_term("paid", Use::Hide, cx);
            });
            assert_eq!(shown(cx), "GET /health table 7|order CUP-000042 made");
            window.render_frame(cx);
            assert!(
                window.try_find_by_label("Any of them").is_some()
                    || window.try_find(("any", 0usize)).is_some()
            );
            view.update(cx, |v, cx| {
                v.terms.clear();
                v.split = true;
                v.refilter(cx);
            });

            // The space between two columns moves, and stays where it was put.
            (0..3).for_each(|_| window.render_frame(cx));
            let wide = |w: &gpui_kit::Window, i: usize| w.find(("lines", i)).bounds();
            let (a, b) = (wide(window, 0), wide(window, 1));
            let gap = point((a.right() + super::BAR + b.left()) / 2. - px(4.), a.center().y);
            window.drag(gap, gap + point(px(150.), px(0.)), cx);
            (0..3).for_each(|_| window.render_frame(cx));
            let moved = f32::from(wide(window, 0).size.width - a.size.width);
            assert!((moved - 150.).abs() < 10., "moved {moved}");
            let kept = crate::state::settings(cx).panes.splits["logs-2"].clone();
            assert!(kept[0] > 0.6, "{kept:?}");

            // Asked by hand, and by the clock.
            let asked = view.read(cx).pace.borrow().asked;
            window.click("refresh", cx);
            assert_eq!(view.read(cx).pace.borrow().asked, asked + 1);
            crate::settings_view::edit(cx, |s| s.log_every = Every::Hand);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| assert_eq!(view.read(cx).pace.borrow().every, Every::Hand));
    }

    trait Rows {
        fn within_row(&self, row: usize) -> gpui_kit::Bounds<gpui_kit::Pixels>;
    }

    impl Rows for gpui_kit::Window {
        fn within_row(&self, row: usize) -> gpui_kit::Bounds<gpui_kit::Pixels> {
            self.find(row).bounds()
        }
    }

    #[gpui_kit::test]
    fn enter_looks_for_groups_instead_of_closing(cx: &mut TestAppContext) {
        // SAFETY: as below.
        unsafe {
            std::env::set_var("AWS_SHARED_CREDENTIALS_FILE", "none");
            std::env::set_var("AWS_CONFIG_FILE", "none");
        }
        crate::window_tests::open("enter", cx);
        let mut form = None;
        let w = cx.open_window(size(px(560.), px(800.)), |window, cx| {
            let f = cx.new(|cx| SourceForm::new(None, window, cx));
            f.update(cx, |f, _| f.cloud = true);
            form = Some(f.clone());
            Root::new(f, window, cx)
        });
        let form = form.unwrap();
        cx.update_window(w.into(), |_, window, cx| {
            window.render_frame(cx);
            let find = window.find_all_by_label("Search log groups")[0].bounds().center();
            window.pointer_down(find, gpui_kit::MouseButton::Left, cx);
            window.pointer_up(find, gpui_kit::MouseButton::Left, cx);
            window.input("bill", cx);
            // Already loaded: typing alone filters, in any letter case.
            form.update(cx, |f, _| f.found = Some(vec!["Shop-Bill-LOGS".into(), "Shop-Api-LOGS".into()]));
            // No request leaves here, `busy` stops it.
            form.update(cx, |f, _| f.busy = true);
            window.press("enter", cx);
            assert!(form.read(cx).error.is_none());
            form.update(cx, |f, _| f.busy = false);
            window.press("enter", cx);
            assert!(form.read(cx).busy, "Enter searches");

            // Two groups are two logs, unless one query covers both.
            let mut names = |live: bool| {
                form.update(cx, |f, cx| {
                    f.live = live;
                    f.groups = vec!["/x/Bill".into(), "Api".into()];
                    let all = f.build(cx).unwrap();
                    assert_eq!(all[0].id, f.id);
                    all.into_iter().map(|s| s.name).collect::<Vec<_>>().join(", ")
                })
            };
            assert_eq!(names(true), "Bill, Api");
            assert_eq!(names(false), "Bill +1");

            // A ticked group makes room for the next search.
            form.update(cx, |f, cx| {
                f.groups.clear();
                f.busy = false;
                f.tick("Shop-Bill-LOGS".into(), window, cx);
            });
            window.render_frame(cx);
            assert_eq!(form.read(cx).find.read(cx).value(), "");
            assert!(form.read(cx).find.focus_handle(cx).is_focused(window));

            // The box for a query grows with it.
            let query = form.read(cx).query.clone();
            form.update(cx, |f, _| f.live = false);
            let mut high = |text: String| {
                query.update(cx, |q, cx| q.set_value(text, window, cx));
                (0..3).for_each(|_| window.render_frame(cx));
                window.find("query").bounds().size.height
            };
            let small = high("fields @message".into());
            let large = high("| limit 1\n".repeat(12));
            assert!(large > small * 1.3 && high("| limit 1\n".repeat(99)) < px(400.), "{small:?} {large:?}");
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn a_locked_account_asks_for_a_code(cx: &mut TestAppContext) {
        // No profiles, so the ones on this computer are not read.
        // SAFETY: Windows and the tests here have no reader that this could disturb.
        unsafe {
            std::env::set_var("AWS_SHARED_CREDENTIALS_FILE", "none");
            std::env::set_var("AWS_CONFIG_FILE", "none");
        }
        crate::window_tests::open("mfa", cx);
        let mut form = None;
        let w = cx.open_window(size(px(560.), px(800.)), |window, cx| {
            let f = cx.new(|cx| SourceForm::new(None, window, cx));
            f.update(cx, |f, _| f.cloud = true);
            form = Some(f.clone());
            Root::new(f, window, cx)
        });
        let form = form.unwrap();
        for locked in [false, true] {
            cx.update_window(w.into(), |_, window, cx| {
                form.update(cx, |f, cx| {
                    f.mfa = locked;
                    f.next = locked.then(|| f.code.clone());
                    cx.notify();
                });
                window.render_frame(cx);
                assert_eq!(window.try_find_by_label("Unlock").is_some(), locked);
                assert_eq!(window.try_find_by_label("6 digits").is_some(), locked);
                assert_eq!(form.read(cx).code.focus_handle(cx).is_focused(window), locked);
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn searching_shows(cx: &mut TestAppContext) {
        crate::window_tests::open("log-busy", cx);
        let mut view = None;
        let w = cx.open_window(size(px(900.), px(500.)), |window, cx| {
            let kind = LogKind::Local { path: "no such file".into(), pattern: String::new() };
            let source = LogSource { id: "s".into(), name: "till".into(), kind };
            let v = cx.new(|cx| LogsView::new(vec![source], window, cx));
            view = Some(v.clone());
            Root::new(v, window, cx)
        });
        let view = view.unwrap();
        let status = |ok: bool, busy: bool| LogEvent::Status {
            source: "s".into(),
            ok,
            text: if busy { "Searching" } else { "Live" }.into(),
            mfa: !ok,
            busy,
        };
        let line = LogLine {
            source: "s".into(),
            origin: String::new(),
            at: chrono::Local::now(),
            level: Level::Info,
            text: "one".into(),
        };
        cx.update_window(w.into(), |_, window, cx| {
            let mut after = |e: Vec<LogEvent>, unlocking: bool| {
                view.update(cx, |v, cx| {
                    v.unlocking = unlocking;
                    v.take(e, cx)
                });
                window.render_frame(cx);
                (view.read(cx).searching(), window.try_find("searching").is_some())
            };
            assert_eq!(after(vec![status(false, false)], false), (None, false));
            // From the code to the first answer something is always said.
            let code = Some("Unlocking with your code".to_owned());
            assert_eq!(after(vec![], true), (code, false));
            assert_eq!(after(vec![status(true, true)], false), (Some("till: Searching".into()), false));
            // With lines already there it stands above them.
            assert!(after(vec![LogEvent::Lines(vec![line])], false).1);
            assert_eq!(after(vec![status(true, false)], false), (None, false));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn control_characters_have_names(cx: &mut TestAppContext) {
        crate::window_tests::open("log-names", cx);
        let mut view = None;
        let w = cx.open_window(size(px(1200.), px(500.)), |window, cx| {
            let kind = LogKind::Local { path: "no such file".into(), pattern: String::new() };
            let source = LogSource { id: "s".into(), name: "s".into(), kind };
            let v = cx.new(|cx| LogsView::new(vec![source], window, cx));
            view = Some(v.clone());
            Root::new(v, window, cx)
        });
        let view = view.unwrap();
        cx.update_window(w.into(), |_, window, cx| {
            let line = |text: String| LogLine {
                source: "s".into(),
                origin: "a.log".into(),
                at: chrono::Local::now(),
                level: Level::Info,
                text,
            };
            // Both take the same room: ENQ has three letters.
            let lines = vec![line("\u{5}".repeat(40)), line("x".repeat(120))];
            view.update(cx, |v, cx| v.push(lines, cx));
            (0..3).for_each(|_| window.render_frame(cx));
            let mut take = |row: usize, to: f32| {
                let b = window.within_row(row);
                let at = |x: f32| point(b.left() + px(x), b.top() + px(8.));
                window.drag(at(150.), at(to), cx);
                window.render_frame(cx);
                view.read(cx).selected_text().unwrap()
            };
            // What is copied is the text itself, not the names.
            let (a, b) = (take(0, 350.), take(1, 350.));
            let (names, plain) = if a.starts_with('x') { (b, a) } else { (a, b) };
            assert!(names.chars().all(|c| c == '\u{5}'), "{names:?}");
            assert!(plain.len() > 9 && plain.len().abs_diff(names.len() * 3) <= 3, "{plain} {names:?}");
        })
        .unwrap();
    }

    /// The logs with what floats over them, as the window draws it.
    struct Held(gpui_kit::Entity<LogsView>);

    impl gpui_kit::Render for Held {
        fn render(&mut self, _: &mut gpui_kit::Window, cx: &mut Context<Self>) -> impl gpui_kit::IntoElement {
            use gpui_kit::{ParentElement as _, Styled as _};
            gpui_kit::div().size_full().child(self.0.clone()).child(crate::float::float(cx))
        }
    }

    #[gpui_kit::test]
    fn chips_are_dragged_and_coloured(cx: &mut TestAppContext) {
        crate::window_tests::open("log-chips", cx);
        // The log is followed on a thread of its own, which reports when it likes.
        cx.executor().allow_parking();
        let mut view = None;
        let w = cx.open_window(size(px(1100.), px(700.)), |window, cx| {
            let kind = LogKind::Local { path: "no such file".into(), pattern: String::new() };
            let source = LogSource { id: "s".into(), name: "s".into(), kind };
            let v = cx.new(|cx| LogsView::new(vec![source], window, cx));
            view = Some(v.clone());
            Root::new(cx.new(|_| Held(v)), window, cx)
        });
        let view = view.unwrap();
        let act = |cx: &mut TestAppContext, f: &dyn Fn(&mut gpui_kit::Window, &mut gpui_kit::App)| {
            cx.update_window(w.into(), |_, window, cx| {
                f(window, cx);
                (0..3).for_each(|_| window.render_frame(cx));
            })
            .unwrap();
            cx.run_until_parked();
        };
        let chips = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let v = view.read(cx);
                v.terms.iter().map(|t| (t.text.clone(), t.how, t.hue)).collect::<Vec<_>>()
            })
        };
        act(cx, &|_, cx| {
            view.update(cx, |v, cx| {
                v.add_term("one", Use::Mark, cx);
                v.add_term("two", Use::Mark, cx);
                v.add_term("gone", Use::Hide, cx);
            })
        });
        // Dragged onto the near half of the first one, the second goes before it.
        act(cx, &|window, cx| {
            let chip = |i: usize| window.find(("chip", i)).bounds();
            let to = point(chip(0).left() + px(4.), chip(0).center().y);
            window.drag(point(chip(1).left() + px(40.), chip(1).center().y), to, cx);
        });
        let now = chips(cx);
        assert_eq!(now[0], ("two".into(), Use::Mark, Some(1)), "{now:?}");
        assert_eq!(now[1], ("one".into(), Use::Mark, Some(0)));
        // Onto a chip of another group, it does what that one does.
        act(cx, &|window, cx| {
            let chip = |i: usize| window.find(("chip", i)).bounds();
            window.drag(
                point(chip(0).left() + px(40.), chip(0).center().y),
                point(chip(2).right() - px(4.), chip(2).center().y),
                cx,
            );
        });
        assert_eq!(chips(cx)[2], ("two".into(), Use::Hide, Some(1)));
        // The colours are in a menu of their own.
        act(cx, &|window, cx| window.right_click(("chip", 0usize), cx));
        act(cx, &|window, cx| window.press("up", cx));
        act(cx, &|window, cx| window.press("right", cx));
        act(cx, &|window, cx| window.click(("more", 1usize), cx));
        cx.update(|cx| {
            let t = &view.read(cx).terms[0];
            assert_eq!(t.rgb, Some(crate::color_card::MORE[1].0), "{}", t.text);
        });
    }

    #[gpui_kit::test]
    fn a_time_is_picked_for_queries_alone(cx: &mut TestAppContext) {
        crate::window_tests::open("log-range", cx);
        // The log is followed on a thread of its own, which reports when it likes.
        cx.executor().allow_parking();
        let mut view = None;
        let w = cx.open_window(size(px(1100.), px(800.)), |window, cx| {
            let file = LogKind::Local { path: "no such file".into(), pattern: String::new() };
            let source = LogSource { id: "f".into(), name: "f".into(), kind: file };
            let v = cx.new(|cx| LogsView::new(vec![source], window, cx));
            view = Some(v.clone());
            Root::new(cx.new(|_| Held(v)), window, cx)
        });
        let view = view.unwrap();
        let act = |cx: &mut TestAppContext, f: &dyn Fn(&mut gpui_kit::Window, &mut gpui_kit::App)| {
            cx.update_window(w.into(), |_, window, cx| {
                f(window, cx);
                (0..3).for_each(|_| window.render_frame(cx));
            })
            .unwrap();
            cx.run_until_parked();
        };
        eprintln!("STEP 1");
        act(cx, &|window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("range").is_none() && window.try_find("every").is_some());
            let kind = LogKind::CloudWatch {
                profile: "none".into(),
                region: "none".into(),
                groups: vec!["group".into()],
                query: "fields @message".into(),
                minutes: 15,
                between: None,
            };
            view.update(cx, |v, cx| v.put(LogSource { id: "q".into(), name: "q".into(), kind }, cx));
        });
        eprintln!("STEP 2");
        act(cx, &|window, cx| {
            assert!(window.try_find("every").is_none(), "the picker has it");
            let note = view.read(cx).only_for().unwrap();
            assert_eq!(note, "Applies to q. Other logs are not affected.");
            assert_eq!(view.read(cx).covers(), "Last 15 min");
            window.click("range", cx);
        });
        eprintln!("STEP 3");
        act(cx, &|window, cx| {
            assert!(window.try_find("range-note").is_some());
            window.click(("preset", 3usize), cx)
        });
        eprintln!("STEP 4");
        cx.update(|cx| assert_eq!(view.read(cx).covers(), "Last 1 h"));
        eprintln!("STEP 5");
        cx.update(|cx| assert_eq!(view.read(cx).look().span, Some(api_er_core::span::Span::Last(60))));

        // With the query switched off there is no time to choose.
        for (off, shown) in [(vec!["q".to_owned()], false), (vec![], true)] {
            act(cx, &|window, cx| {
                view.update(cx, |v, cx| {
                    v.hidden = off.clone();
                    v.refilter(cx);
                });
                window.render_frame(cx);
                assert_eq!(window.try_find("range").is_some(), shown);
                assert_eq!(window.try_find("every").is_some(), !shown);
            });
        }

        // Today from its first to its last minute, then back to what the log says itself.
        eprintln!("STEP 6");
        act(cx, &|window, cx| window.click("range", cx));
        eprintln!("STEP 7");
        act(cx, &|window, cx| window.click(("range-kind", 1usize), cx));
        eprintln!("STEP 8");
        act(cx, &|window, cx| window.click("range-apply", cx));
        eprintln!("STEP 9");
        cx.update(|cx| {
            let span = view.read(cx).look().span;
            assert!(
                matches!(span, Some(api_er_core::span::Span::Between(a, b)) if b - a > 80_000),
                "{span:?}"
            );
        });
        eprintln!("STEP 10");
        act(cx, &|window, cx| window.click("range", cx));
        eprintln!("STEP 11");
        act(cx, &|window, cx| window.click("range-reset", cx));
        eprintln!("STEP 12");
        cx.update(|cx| assert_eq!(view.read(cx).look().span, None));

        // The dialog of a log picks its own time the same way, over the dialog.
        eprintln!("STEP 13");
        act(cx, &|window, cx| {
            let source = view.read(cx).sources[1].clone();
            super::open_editor(view.clone(), Some(source), window, cx);
        });
        eprintln!("STEP 14");
        act(cx, &|window, cx| window.click("form-range", cx));
        eprintln!("STEP 15");
        act(cx, &|window, cx| window.click(("preset", 4usize), cx));
        eprintln!("STEP 16");
        act(cx, &|window, cx| window.click("ok", cx));
        eprintln!("STEP 17");
        cx.update(|cx| {
            let kind = &view.read(cx).sources[1].kind;
            assert!(matches!(kind, LogKind::CloudWatch { minutes: 180, between: None, .. }), "{kind:?}");
        });
    }

    #[gpui_kit::test]
    fn fields_are_ticked_into_a_table(cx: &mut TestAppContext) {
        crate::window_tests::open("log-table", cx);
        // The log is followed on a thread of its own, which reports when it likes.
        cx.executor().allow_parking();
        let mut view = None;
        let w = cx.open_window(size(px(1100.), px(700.)), |window, cx| {
            let kind = LogKind::Local { path: "no such file".into(), pattern: String::new() };
            let source = LogSource { id: "s".into(), name: "s".into(), kind };
            let v = cx.new(|cx| LogsView::new(vec![source], window, cx));
            view = Some(v.clone());
            Root::new(cx.new(|_| Held(v)), window, cx)
        });
        let view = view.unwrap();
        let act = |cx: &mut TestAppContext, f: &dyn Fn(&mut gpui_kit::Window, &mut gpui_kit::App)| {
            cx.update_window(w.into(), |_, window, cx| {
                f(window, cx);
                (0..3).for_each(|_| window.render_frame(cx));
            })
            .unwrap();
            cx.run_until_parked();
        };
        act(cx, &|window, cx| {
            view.update(cx, |v, cx| {
                v.recall("table-test", window, cx);
            })
        });
        act(cx, &|_, cx| {
            view.update(cx, |v, cx| {
                let line = |text: &str| LogLine {
                    source: "s".into(),
                    origin: "o".into(),
                    at: chrono::Local::now(),
                    level: Level::Info,
                    text: text.into(),
                };
                v.push(vec![line("app=shop code=7"), line("nothing to find")], cx);
            })
        });
        // The first time, the chooser comes with the table.
        act(cx, &|window, cx| window.click("table", cx));
        act(cx, &|window, cx| window.click(("field", 1usize), cx));
        act(cx, &|window, cx| window.click(("field", 0usize), cx));
        cx.update(|cx| {
            let v = view.read(cx);
            assert_eq!(v.columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["code", "app"]);
            let text = v.visible_text();
            assert!(text.starts_with("time\tcode\tapp\n"), "{text}");
            assert!(text.contains("\t7\tshop\n") && text.contains("\tnothing to find\n"), "{text}");
        });
        // A column is carried up in the chooser, and its edge dragged in the table.
        act(cx, &|window, cx| {
            let grip = |i: usize| window.find(("col-grip", i)).bounds().center();
            window.drag(grip(1), grip(0), cx);
        });
        cx.update(|cx| assert_eq!(view.read(cx).columns[0].name, "app"));
        act(cx, &|window, cx| {
            let edge = window.find(("widen", 0usize)).bounds().center();
            window.drag(edge, point(edge.x + px(80.), edge.y), cx);
        });
        cx.update(|cx| assert!(view.read(cx).columns[0].width.is_some()));
        act(cx, &|window, cx| window.click(("col-drop", 1usize), cx));
        act(cx, &|window, cx| window.click("columns-done", cx));
        // A line with none of the columns is still text to select.
        act(cx, &|window, cx| {
            let v = view.read(cx);
            let rows = v.shown[0].rows.clone();
            let row = rows.iter().position(|i| v.lines[*i].text.starts_with("nothing")).unwrap();
            let at = window.find(("lines", 0usize)).bounds().origin;
            let y = at.y + v.row * (row as f32 + 0.5);
            window.drag(point(at.x + px(100.), y), point(at.x + px(220.), y), cx);
        });
        cx.update(|cx| {
            let text = view.read(cx).selected_text();
            assert!(text.as_ref().is_some_and(|t| "nothing to find".contains(t.as_str())), "{text:?}");
        });
        act(cx, &|window, cx| {
            assert!(window.try_find("chooser").is_none());
            window.click(("lines", 0usize), cx);
        });
        cx.update(|cx| {
            let look = view.read(cx).look();
            assert!(look.table && look.columns.len() == 1, "{look:?}");
            let kept = crate::state::state(cx).read(cx).log_look("table-test");
            assert_eq!(kept.columns, look.columns);
        });
        act(cx, &|window, cx| {
            let line = view.read(cx).lines.iter().find(|l| l.text.starts_with("nothing")).unwrap().clone();
            view.update(cx, |v, cx| v.selection_column(&line, 8..10, window, cx));
        });
        act(cx, &|window, cx| window.press("enter", cx));
        cx.update(|cx| {
            let v = view.read(cx);
            assert_eq!(v.columns.len(), 2, "{:?}", v.columns);
            assert!(v.visible_text().contains("\tto\n"), "{}", v.visible_text());
        });
        act(cx, &|window, cx| window.click("table", cx));
        cx.update(|cx| assert!(!view.read(cx).look().table));
        // A table of no columns is no table.
        act(cx, &|window, cx| {
            view.update(cx, |v, cx| {
                v.columns.clear();
                v.set_table(true, window, cx);
            })
        });
        act(cx, &|window, cx| window.click("columns-done", cx));
        cx.update(|cx| assert!(!view.read(cx).look().table));
    }

    #[gpui_kit::test]
    fn a_chip_goes_to_its_lines(cx: &mut TestAppContext) {
        crate::window_tests::open("log-jump", cx);
        // The log is followed on a thread of its own, which reports when it likes.
        cx.executor().allow_parking();
        let mut view = None;
        let w = cx.open_window(size(px(700.), px(400.)), |window, cx| {
            let kind = LogKind::Local { path: "no such file".into(), pattern: String::new() };
            let source = LogSource { id: "s".into(), name: "s".into(), kind };
            let v = cx.new(|cx| LogsView::new(vec![source], window, cx));
            view = Some(v.clone());
            Root::new(v, window, cx)
        });
        let view = view.unwrap();
        let act = |cx: &mut TestAppContext, f: &dyn Fn(&mut gpui_kit::Window, &mut gpui_kit::App)| {
            cx.update_window(w.into(), |_, window, cx| {
                f(window, cx);
                (0..2).for_each(|_| window.render_frame(cx));
            })
            .unwrap();
            cx.run_until_parked();
        };
        act(cx, &|window, cx| {
            let start = chrono::Local::now();
            let line = |i: usize| LogLine {
                source: "s".into(),
                origin: "a.log".into(),
                at: start + chrono::Duration::seconds(i as i64),
                level: Level::Info,
                text: match i {
                    50 | 150 => format!("{}\u{5}0\u{5} {i}", "word ".repeat(60)),
                    _ => format!("line {i}"),
                },
            };
            view.update(cx, |v, cx| v.push((0..200).map(line).collect(), cx));
            view.update(cx, |v, cx| v.typed.focus_handle(cx).focus(window, cx));
        });
        // What is pasted shows by name, and stands for itself.
        act(cx, &|window, cx| {
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("\u{5}0\u{5}".into()));
            window.press("ctrl-v", cx);
        });
        let field =
            |cx: &mut TestAppContext| cx.update(|cx| view.read(cx).typed.read(cx).value().to_string());
        assert_eq!(field(cx), "\u{2039}ENQ\u{203a}0\u{2039}ENQ\u{203a}");
        cx.update(|cx| assert_eq!(view.read(cx).shown[0].rows.len(), 2));
        // One Backspace takes a whole name.
        act(cx, &|window, cx| window.press("backspace", cx));
        assert_eq!(field(cx), "\u{2039}ENQ\u{203a}0");
        act(cx, &|window, cx| window.press("ctrl-v", cx));
        assert_eq!(field(cx), "\u{2039}ENQ\u{203a}0\u{2039}ENQ\u{203a}0\u{2039}ENQ\u{203a}");
        act(cx, &|window, cx| {
            view.update(cx, |v, cx| {
                v.typed.update(cx, |t, cx| t.set_value("", window, cx));
                v.add_term("\u{5}0\u{5}", Use::Mark, cx);
            })
        });

        // A click goes to the newest one, the next click to the one after it, and round again.
        let at = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let v = view.read(cx);
                let (g, c) = (&v.scroll[0], &v.shown[0]);
                assert_eq!(v.selected_text().as_deref(), Some("\u{5}0\u{5}"));
                assert!(!v.stick && g.offset().x < px(0.), "{:?}", g.offset());
                // That line alone is marked, in the colour of the chip.
                let marked: Vec<_> = v.lines.iter().filter_map(|l| v.found(l, cx)).collect();
                assert_eq!(marked, [v.hue(0, cx)]);
                assert!(v.led(0, cx).is_none(), "one column needs no mark");
                let top = super::row_at(&c.sizes, -g.offset().y);
                (v.jumped("\u{5}0\u{5}").unwrap(), top)
            })
        };
        act(cx, &|window, cx| window.click(("term", 0usize), cx));
        let (first, top) = at(cx);
        assert!(first == "1/2" && (35..=49).contains(&top), "{top}");
        act(cx, &|window, cx| window.click(("term", 0usize), cx));
        let (second, top) = at(cx);
        assert!(second == "2/2" && (135..=149).contains(&top), "{top}");
        act(cx, &|window, cx| window.click(("term", 0usize), cx));
        assert_eq!(at(cx).0, "1/2");

        // With a column for each log, the one it is in is marked too.
        act(cx, &|window, cx| {
            view.update(cx, |v, cx| {
                v.sources.push(LogSource { id: "t".into(), ..v.sources[0].clone() });
                v.split = true;
                v.refilter(cx);
            });
            window.render_frame(cx);
            let v = view.read(cx);
            assert_eq!([v.led(0, cx), v.led(1, cx)], [Some(v.hue(0, cx)), None]);
        });
        // A click elsewhere takes the mark away.
        act(cx, &|window, cx| {
            view.update(cx, |v, _| v.touch.selection = None);
            window.render_frame(cx);
            assert!(view.read(cx).lines.iter().all(|l| view.read(cx).found(l, cx).is_none()));
        });
        // A colour stays through an edit.
        act(cx, &|_, cx| {
            view.update(cx, |v, cx| {
                v.terms[0].hue = Some(4);
                v.refilter(cx);
            })
        });
        cx.update(|cx| {
            let v = view.read(cx);
            assert_eq!((v.terms[0].hue, v.hue(0, cx)), (Some(4), crate::theme::skin(cx).hues[4]));
            assert_eq!(Chip::from(&v.terms[0]).term().unwrap().hue, Some(4));
        });
        act(cx, &|window, cx| view.update(cx, |v, cx| v.edit_term(0, window, cx)));
        assert_eq!(field(cx), "\u{2039}ENQ\u{203a}0\u{2039}ENQ\u{203a}");
        act(cx, &|window, cx| view.update(cx, |v, cx| v.enter(window, cx)));
        cx.update(|cx| {
            let t = &view.read(cx).terms[0];
            assert_eq!((t.text.as_str(), t.hue, t.how), ("\u{5}0\u{5}", Some(4), Use::Mark));
        });
    }
}
