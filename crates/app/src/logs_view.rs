//! Live logs from files, folders and CloudWatch, together or side by side.
//! The same view is a tab of its own and a section inside a request.

use crate::kv::{PickWhat, pick};
use crate::log_text::{coloured, coloured_row};
use crate::ui::*;
use api_er_core::logs::{Filter, Level, LogEvent, LogLine, follow, has_time, newest_first};
use api_er_core::{Id, LogKind, LogSource, cloudwatch, new_id};
use gpui_kit::component::dialog::{DialogAction, DialogFooter};
use gpui_kit::component::input::Enter;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarAxis, ScrollbarHandle, ScrollbarMode};
use std::cell::Cell;
use std::collections::HashMap;

const KEEP: usize = 50_000;

/// The list of sources was edited and should be saved by the owner.
pub struct SourcesChanged(pub Vec<LogSource>);

/// How much of a line is drawn: payloads can be huge, and a click shows the rest.
const LINE: usize = 2000;
const DETAIL: usize = 64 * 1024;

/// Room for a scrollbar beside the lines.
const BAR: Pixels = px(12.);

/// A list's place, which remembers that a scrollbar moved it up or down.
#[derive(Clone, Default)]
struct Grip {
    list: UniformListScrollHandle,
    moved: Rc<Cell<bool>>,
    /// Rows as last drawn, to know their height.
    drawn: Rc<Cell<usize>>,
}

impl Grip {
    fn row_height(&self) -> Option<Pixels> {
        let all = self.list.0.borrow().last_item_size?.contents.height;
        (self.drawn.get() > 0).then(|| all / self.drawn.get() as f32)
    }
}

impl ScrollbarHandle for Grip {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.list.viewport_bounds()
    }

    fn offset(&self) -> gpui_kit::Point<Pixels> {
        self.list.offset()
    }

    fn set_offset(&self, to: gpui_kit::Point<Pixels>) {
        if to.y != self.offset().y {
            self.moved.set(true);
        }
        self.list.set_offset(to);
    }

    fn content_size(&self) -> Size<Pixels> {
        self.list.content_size()
    }
}

/// Lines that pass the filter.
#[derive(Clone)]
struct Column {
    /// Of one log, or of all.
    source: Option<Id>,
    /// Indexes into `lines`, the newest on top.
    rows: Rc<Vec<usize>>,
    /// The row with the longest text: it says how far the list scrolls sideways.
    longest: usize,
}

struct Status {
    ok: bool,
    text: String,
    mfa: bool,
}

pub struct LogsView {
    sources: Vec<LogSource>,
    tasks: HashMap<Id, tokio::task::AbortHandle>,
    status: HashMap<Id, Status>,
    hidden: Vec<Id>,
    lines: Vec<Rc<LogLine>>,
    shown: Vec<Column>,
    filter: Entity<InputState>,
    min: Option<Level>,
    split: bool,
    /// New lines wait here while paused.
    held: Vec<LogLine>,
    paused: bool,
    stick: bool,
    selected: Option<usize>,
    scroll: Vec<Grip>,
    tx: tokio::sync::mpsc::UnboundedSender<LogEvent>,
    _pump: Task<()>,
    _sub: Subscription,
}

impl EventEmitter<SourcesChanged> for LogsView {}

impl LogsView {
    pub fn new(sources: Vec<LogSource>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let filter = input("", "Filter: word -not /regex/", window, cx);
        let _sub = cx.subscribe(&filter, |this, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                this.refilter(cx);
            }
        });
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
            hidden: vec![],
            lines: vec![],
            shown: vec![],
            filter,
            min: None,
            split: false,
            held: vec![],
            paused: false,
            stick: true,
            selected: None,
            scroll: vec![],
            tx,
            _pump,
            _sub,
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
        let task = RT.spawn(follow(s, move |e| {
            let _ = tx.send(e);
        }));
        if let Some(old) = self.tasks.insert(id, task.abort_handle()) {
            old.abort();
        }
    }

    fn take(&mut self, batch: Vec<LogEvent>, cx: &mut Context<Self>) {
        let mut fresh = vec![];
        for e in batch {
            match e {
                LogEvent::Status { source, ok, text, mfa } => {
                    self.status.insert(source, Status { ok, text, mfa });
                }
                LogEvent::Lines(l) => fresh.extend(l),
            }
        }
        if self.paused {
            self.held.extend(fresh);
            let extra = self.held.len().saturating_sub(KEEP);
            self.held.drain(..extra);
        } else {
            self.push(fresh, cx);
        }
        cx.notify();
    }

    fn push(&mut self, fresh: Vec<LogLine>, cx: &mut Context<Self>) {
        if fresh.is_empty() {
            return;
        }
        let selected = self.selected.and_then(|i| self.lines.get(i)).cloned();
        let tops = if self.stick { None } else { self.tops() };
        self.lines.extend(fresh.into_iter().map(Rc::new));
        // Several logs arrive in turns, each with a past of its own.
        self.lines.sort_by_key(|l| l.at);
        let extra = self.lines.len().saturating_sub(KEEP);
        self.lines.drain(..extra);
        self.selected = selected.and_then(|s| self.lines.iter().position(|l| Rc::ptr_eq(l, &s)));
        self.refilter(cx);
        // New lines on top push the rest down: whoever reads further down stays with their line.
        for ((top, was), (c, g)) in tops.into_iter().flatten().zip(self.shown.iter().zip(&self.scroll)) {
            let now = c.rows.iter().position(|i| Rc::ptr_eq(&self.lines[*i], &top));
            if let (Some(now), Some(h)) = (now, g.row_height()) {
                let to = g.list.offset();
                g.list.set_offset(point(to.x, to.y - h * (now as f32 - was as f32)));
            }
        }
    }

    /// The line at the top of each column, and its row.
    fn tops(&self) -> Option<Vec<(Rc<LogLine>, usize)>> {
        self.shown
            .iter()
            .zip(&self.scroll)
            .map(|(c, g)| {
                let row = (-g.list.offset().y / g.row_height()?).max(0.) as usize;
                Some((self.lines[*c.rows.get(row)?].clone(), row))
            })
            .collect()
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        let f = Filter::new(&self.filter.read(cx).value(), self.min);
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
                let long = |row: &usize| self.lines[rows[*row]].text.len().min(LINE);
                let longest = (0..rows.len()).max_by_key(long).unwrap_or(0);
                Column { source: c, rows: Rc::new(rows), longest }
            })
            .collect();
        self.scroll.resize_with(self.shown.len(), Grip::default);
        self.let_go();
        if self.stick {
            for g in &self.scroll {
                g.list.scroll_to_item(0, ScrollStrategy::Top);
            }
        }
        cx.notify();
    }

    /// Dragging a scrollbar away from the top means "let me read", like the wheel does.
    fn let_go(&mut self) {
        for g in &self.scroll {
            if g.moved.take() && g.offset().y < px(0.) {
                self.stick = false;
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
        self.selected = None;
        match self.sources.iter_mut().find(|x| x.id == s.id) {
            Some(x) => *x = s.clone(),
            None => self.sources.push(s.clone()),
        }
        self.start(s);
        self.changed(cx);
    }

    fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(t) = self.tasks.remove(id) {
            t.abort();
        }
        self.sources.retain(|s| s.id != id);
        self.lines.retain(|l| l.source != id);
        self.selected = None;
        self.changed(cx);
    }

    fn visible_text(&self) -> String {
        let mut out = String::new();
        for c in &self.shown {
            for i in c.rows.iter() {
                let l = &self.lines[*i];
                out.push_str(&format!("{} [{}] {}\n", l.at.format("%H:%M:%S%.3f"), l.origin, l.text));
            }
        }
        out
    }

    fn column(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Column { source, rows, longest } = self.shown[ix].clone();
        let grip = &self.scroll[ix];
        grip.drawn.set(rows.len());
        let bar = |axis| Scrollbar::new(grip).axis(axis).mode(ScrollbarMode::Always).viewport_from_layout();
        let k = skin(cx);
        let title = source.as_ref().and_then(|s| self.sources.iter().find(|x| x.id == *s));
        let mono = gpui_kit::component::Theme::global(cx).mono_font_size;
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .when_some(title, |d, s| {
                d.child(
                    h_flex()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .text_sm()
                        .child(div().size(rems(0.5)).rounded_full().bg(self.color(&s.id, cx)))
                        .child(s.name.clone()),
                )
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            ("log", ix),
                            rows.len(),
                            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                                range
                                    .filter_map(|i| {
                                        let at = *rows.get(i)?;
                                        let l = this.lines.get(at)?.clone();
                                        let on = this.selected == Some(at);
                                        let color = if l.level == Level::Debug { k.muted } else { k.text };
                                        let tint = match l.level {
                                            Level::Error => Some(k.bad.opacity(0.1)),
                                            Level::Warn => Some(k.warn.opacity(0.08)),
                                            _ => None,
                                        };
                                        Some(
                                            h_flex()
                                                .id(i)
                                                .w_full()
                                                .gap_2()
                                                .px_2()
                                                .h(mono * 1.65)
                                                .whitespace_nowrap()
                                                .cursor_pointer()
                                                .map(|d| {
                                                    if on {
                                                        d.bg(k.accent.opacity(0.2))
                                                    } else {
                                                        d.when_some(tint, |d, t| d.bg(t))
                                                            .hover(|d| d.bg(k.raised))
                                                    }
                                                })
                                                .child(
                                                    div()
                                                        .flex_none()
                                                        .w(px(3.))
                                                        .h(relative(0.7))
                                                        .rounded_full()
                                                        .bg(this.color(&l.source, cx)),
                                                )
                                                .when(!has_time(&l.text), |d| {
                                                    d.child(
                                                        div()
                                                            .flex_none()
                                                            .text_color(k.muted)
                                                            .child(l.at.format("%H:%M:%S").to_string()),
                                                    )
                                                })
                                                .child(
                                                    div()
                                                        .flex_none()
                                                        .text_color(color)
                                                        .child(coloured_row(&l.text, LINE, cx)),
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.selected = (this.selected != Some(at)).then_some(at);
                                                    cx.notify();
                                                })),
                                        )
                                    })
                                    .collect()
                            }),
                        )
                        .track_scroll(&grip.list)
                        .with_width_from_item(Some(longest))
                        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                        .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                            // Scrolling down means "let me read".
                            if e.delta.pixel_delta(px(20.)).y < px(0.) && this.stick {
                                this.stick = false;
                                cx.notify();
                            }
                        }))
                        .absolute()
                        .top_0()
                        .left_0()
                        .right(BAR)
                        .bottom(BAR)
                        .font_family(CODE_FONT)
                        .text_size(mono),
                    )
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
                    } else {
                        div().size(rems(0.5)).rounded_full().bg(self.color(&s.id, cx)).into_any_element()
                    })
                    .child(s.name.clone())
                    .when(!tip.is_empty(), |d| {
                        d.tooltip(move |w, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                        })
                    })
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        if self.sources.is_empty() {
            return empty(IconName::ScrollText, "Watch a log file, a folder or CloudWatch", cx)
                .child(add("first").primary())
                .into_any_element();
        }
        let count: usize = self.shown.iter().map(|c| c.rows.len()).sum();
        let level = |l: Option<Level>, name: &'static str| (l, SharedString::from(name));
        let this = me.clone();
        let locked = self.sources.iter().find(|s| self.status.get(&s.id).is_some_and(|s| s.mfa)).cloned();
        let detail = self.selected.and_then(|i| self.lines.get(i)).cloned();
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
                                .label("Enter MFA code")
                                .on_click(move |_, w, cx| ask_code(s.clone(), w, cx)),
                        )
                    })
                    .child(add("more").ghost().small()),
            )
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        div().flex_1().min_w(rems(12.)).child(
                            Input::new(&self.filter)
                                .small()
                                .cleanable(true)
                                .prefix(icon(IconName::ListFilter).xsmall().text_color(k.muted)),
                        ),
                    )
                    .child(segmented(
                        "level",
                        [
                            level(None, "All"),
                            level(Some(Level::Warn), "Warnings"),
                            level(Some(Level::Error), "Errors"),
                        ],
                        self.min,
                        cx,
                        move |v, _, cx| {
                            this.update(cx, |this, cx| {
                                this.min = v;
                                this.refilter(cx);
                            })
                        },
                    ))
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
                                this.refilter(cx);
                            })),
                    )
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
                        tool("copy", IconName::Copy, "Copy shown lines")
                            .on_click(cx.listener(|this, _, w, cx| copy(this.visible_text(), "Log", w, cx))),
                    )
                    .child(tool("clear", IconName::Trash, "Clear the view").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.lines.clear();
                            this.held.clear();
                            this.selected = None;
                            this.refilter(cx);
                        },
                    ))),
            )
            .child(if count == 0 {
                let held = if self.paused && !self.held.is_empty() {
                    format!("Paused, {} new lines waiting", self.held.len())
                } else if self.lines.is_empty() {
                    let why = self.status.values().find(|s| !s.ok).map(|s| s.text.clone());
                    why.unwrap_or("Waiting for new lines".into())
                } else {
                    "Nothing matches the filter".into()
                };
                div().flex_1().min_h_0().child(empty(IconName::ScrollText, held, cx)).into_any_element()
            } else {
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .gap_2()
                    .children((0..self.shown.len()).map(|i| self.column(i, cx)))
                    .into_any_element()
            })
            .when_some(detail, |d, l| {
                let text = l.text.clone();
                let key = SharedString::from(format!("line-{:p}", Rc::as_ptr(&l)));
                d.child(slide(
                    key,
                    0.,
                    14.,
                    h_flex()
                        .items_start()
                        .gap_2()
                        .p_3()
                        .rounded(px(8.))
                        .bg(k.raised)
                        .child(
                            v_flex()
                                .id("detail")
                                .flex_1()
                                .min_w_0()
                                .max_h(rems(12.))
                                .overflow_y_scrollbar()
                                .gap_1()
                                .child(div().text_xs().text_color(k.muted).child(l.origin.clone()))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_family(CODE_FONT)
                                        .child(coloured(&l.text, DETAIL, cx)),
                                ),
                        )
                        .child(
                            tool("copy-line", IconName::Copy, "Copy line")
                                .on_click(move |_, w, cx| copy(text.clone(), "Line", w, cx)),
                        ),
                    cx,
                ))
            })
            .into_any_element()
    }
}

/// Ask for the code from the person's authenticator app. The logs carry on by themselves.
fn ask_code(s: LogSource, window: &mut Window, cx: &mut App) {
    let LogKind::CloudWatch { profile, region, .. } = s.kind else { return };
    ask_for(
        "MFA code",
        "",
        "6 digits from your authenticator app",
        "Unlock",
        window,
        cx,
        move |code, w, cx| {
            let (profile, region) = (profile.clone(), region.clone());
            let task = RT.spawn(async move { cloudwatch::unlock(&profile, &region, &code).await });
            w.spawn(cx, async move |cx| {
                let r = task.await;
                let _ = cx.update(|w, cx| match r {
                    Ok(Ok(())) => toast_ok("Unlocked for 12 hours", w, cx),
                    Ok(Err(e)) => toast_err(format!("{e:#}"), w, cx),
                    Err(e) => toast_err(e.to_string(), w, cx),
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
    busy: bool,
    error: Option<String>,
    /// The account wants an MFA code first.
    mfa: bool,
    code: Entity<InputState>,
    _typed: Subscription,
}

const DEFAULT_QUERY: &str =
    "fields @timestamp, @message\n| filter @message like /ERROR/\n| sort @timestamp desc\n| limit 200";

fn open_editor(view: Entity<LogsView>, s: Option<LogSource>, window: &mut Window, cx: &mut App) {
    let title = if s.is_some() { "Edit log" } else { "Add log" };
    let form = cx.new(|cx| SourceForm::new(s, window, cx));
    window.open_dialog(cx, move |d, _, _| {
        let (f, v) = (form.clone(), view.clone());
        d.title(title)
            .w(px(560.))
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
        match s.map(|s| s.kind) {
            Some(LogKind::Local { path: p, pattern: q }) => (path, pattern) = (p, q),
            Some(LogKind::CloudWatch { profile: a, region: b, groups: c, query: d, minutes: e }) => {
                (profile, region, groups, query, minutes, cloud) = (a, b, c, d, e, true);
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
        let _typed = cx.observe(&find, |_, _, cx| cx.notify());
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
            query: editor(if live { DEFAULT_QUERY } else { &query }, "text", window, cx),
            minutes: input(&minutes.to_string(), "15", window, cx),
            busy: false,
            error: None,
            mfa: false,
            code: input("", "6 digits", window, cx),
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
            let kind = |groups: &[String]| LogKind::CloudWatch {
                profile: self.profile.clone(),
                region: get(&self.region, cx),
                groups: groups.to_vec(),
                query: query.clone(),
                minutes: get(&self.minutes, cx).parse().unwrap_or(15),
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
                        this.search(cx);
                    }
                    Ok(Err(e)) => this.error = Some(format!("{e:#}")),
                    Err(e) => this.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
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
    div().flex_1().min_w_0().child(Input::new(e)).capture_action(cx.listener(
        move |this, _: &Enter, _, cx| {
            cx.stop_propagation();
            on(this, cx);
        },
    ))
}

/// More log groups than this are not drawn at once.
const SHOWN: usize = 200;

impl Render for SourceForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
            .child(row("Name", Input::new(&self.name).into_any_element()));
        let base = if !self.cloud {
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
                    .child(Input::new(&self.path))
                    .child(browse("dir", IconName::FolderOpen, "Choose folder", PickWhat::Folder))
                    .child(browse("file", IconName::File, "Choose file", PickWhat::Files))
                    .into_any_element(),
            ))
            .child(row("Files", Input::new(&self.pattern).into_any_element()))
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
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    match this.groups.iter().position(|x| *x == g) {
                                        Some(i) => drop(this.groups.remove(i)),
                                        None => this.groups.push(g.clone()),
                                    }
                                    cx.notify();
                                }))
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
                    .child(div().text_sm().text_color(k.muted).child("last"))
                    .child(div().w(rems(4.)).child(Input::new(&self.minutes).small()))
                    .child(div().text_sm().text_color(k.muted).child("minutes"))
                    .into_any_element(),
            ))
            .when(!self.live, |d| {
                d.child(row(
                    "Query",
                    div().h(rems(8.)).child(Editor::new(&self.query).h(relative(1.))).into_any_element(),
                ))
                .child(row(
                    "",
                    div()
                        .text_xs()
                        .text_color(k.muted)
                        .child("Runs every 30 seconds while open. AWS charges per GB scanned.")
                        .into_any_element(),
                ))
            })
        };
        base.when_some(self.error.clone(), |d, e| d.child(div().text_sm().text_color(k.bad).child(e)))
    }
}

#[cfg(test)]
mod tests {
    use super::{LogsView, SourceForm};
    use api_er_core::logs::{Level, LogLine};
    use api_er_core::{LogKind, LogSource};
    use gpui_kit::base::{Root, ScrollbarHandle as _};
    use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
    use gpui_kit::{AppContext as _, TestAppContext, point, px, size};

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
                    cx.notify();
                });
                window.render_frame(cx);
                assert_eq!(window.try_find_by_label("Unlock").is_some(), locked);
                assert_eq!(window.try_find_by_label("6 digits").is_some(), locked);
            })
            .unwrap();
        }
    }
}
