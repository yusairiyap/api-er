//! Run a folder of requests in order, or put it under load and watch it live.

use crate::kv::{PickWhat, pick};
use crate::mood::{Mood, mood};
use crate::response_view::{popup, save_file};
use crate::state::{settings, state};
use crate::ui::*;
use api_er_core::runner::*;
use api_er_core::send::{Progress, Stage};
use api_er_core::store::{RunEntry, RunLine};
use api_er_core::vars::VarMap;
use api_er_core::{Exchange, Id, Inherited, Request, new_id};
use gpui_kit::component::chart::{AreaChart, BarChart};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::switch::Switch;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Someone changed the order, which the session keeps.
pub struct Arranged;
impl EventEmitter<Arranged> for RunnerView {}

/// A request on its way to another place in the run.
#[derive(Clone)]
struct DragRow {
    from: usize,
    name: SharedString,
}

impl Render for DragRow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        div()
            .px_3()
            .py_1()
            .rounded(px(8.))
            .bg(k.accent)
            .text_color(k.on_accent)
            .text_sm()
            .child(self.name.clone())
    }
}

/// How high a request in the list is, in rems.
const ITEM: f32 = 2.;

struct Entry {
    req: Request,
    on: bool,
}

/// A request on its way.
pub struct Flight {
    iteration: usize,
    item: usize,
    progress: Progress,
    since: Instant,
}

/// The requests of a run that are under way. Fed with its events.
#[derive(Default)]
pub struct Flights(Vec<Flight>);

impl Flights {
    /// Keep track, and hand on what has come back.
    pub fn track(&mut self, e: Event) -> Option<(usize, Rc<Exchange>)> {
        match e {
            Event::Started { iteration, item, progress } => {
                self.0.push(Flight { iteration, item, progress, since: Instant::now() });
                None
            }
            Event::Done { iteration, item, exchange } => {
                self.0.retain(|f| (f.iteration, f.item) != (iteration, item));
                Some((iteration, Rc::new(*exchange)))
            }
        }
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// The one that takes longest, in words: what it is busy with and for how long.
    pub fn words(&self) -> Option<(usize, String)> {
        let f = self.0.first()?;
        let what = match f.progress.stage() {
            Stage::Preparing => "Running the scripts before it",
            Stage::Waiting => "Sent, waiting for the answer",
            Stage::Checking => "Running the scripts after it",
        };
        Some((f.item, format!("{what}, {:.1} s", f.since.elapsed().as_secs_f32())))
    }
}

pub struct RunnerView {
    /// The collection, folder or request this tab runs.
    pub folder: Id,
    pub title: String,
    items: Vec<Entry>,
    /// The order someone put them in. Empty: as in the collection.
    order: Vec<Id>,
    list: UniformListScrollHandle,
    /// Where the dragged one would go: before the item with this number.
    gap: Option<usize>,
    load: bool,
    /// Leave the first request out of the times: a server that slept answers it late.
    warm_up: bool,
    // Functional
    iterations: Entity<InputState>,
    delay: Entity<InputState>,
    parallel: Entity<InputState>,
    stop_on_error: bool,
    keep_vars: bool,
    data: Vec<VarMap>,
    data_name: Option<String>,
    // Load
    users: Entity<InputState>,
    amount: Entity<InputState>,
    by_time: bool,
    ramp: Entity<InputState>,
    think: Entity<InputState>,

    cancel: Cancel,
    running: bool,
    results: Vec<(usize, Rc<Exchange>)>,
    /// Where the answer to the very first request is in `results`.
    first: Option<usize>,
    /// For the history: what runs, and since when.
    ran: Vec<Request>,
    began: chrono::DateTime<chrono::Local>,
    flights: Flights,
    /// What each item of the running plan is called, with its badge.
    names: Vec<(String, String)>,
    planned: usize,
    failures_only: bool,
    stats: Option<Arc<Mutex<LoadStats>>>,
    _task: Option<Task<()>>,
}

fn num(e: &Entity<InputState>, cx: &App) -> u64 {
    e.read(cx).value().trim().parse().unwrap_or(0)
}

impl RunnerView {
    /// Name and requests of `id` as saved now.
    fn read(id: &str, cx: &App) -> (String, Vec<Request>) {
        let st = state(cx);
        let Some(c) = st.read(cx).collection_of(id) else { return ("Runner".into(), vec![]) };
        if let Some(r) = c.find(id) {
            return (r.name.clone(), vec![r.clone()]);
        }
        let name = c.clone().folder_mut(id).map(|f| f.name.clone()).unwrap_or_default();
        (name, c.requests(Some(id)).into_iter().cloned().collect())
    }

    /// Catch up with requests added, moved or deleted since, keeping what is unticked.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        let (title, reqs) = Self::read(&self.folder, cx);
        let off: Vec<Id> = self.items.iter().filter(|e| !e.on).map(|e| e.req.id.clone()).collect();
        self.title = title;
        self.items = arrange(reqs, &self.order)
            .into_iter()
            .map(|req| Entry { on: !off.contains(&req.id), req })
            .collect();
        cx.notify();
    }

    pub fn new(folder: Id, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (title, reqs) = Self::read(&folder, cx);
        Self {
            folder,
            title,
            items: reqs.into_iter().map(|req| Entry { req, on: true }).collect(),
            order: vec![],
            list: UniformListScrollHandle::new(),
            gap: None,
            load: false,
            warm_up: false,
            iterations: input("1", "1", window, cx),
            delay: input("0", "0", window, cx),
            parallel: input("1", "1", window, cx),
            stop_on_error: false,
            keep_vars: true,
            data: vec![],
            data_name: None,
            users: input("10", "10", window, cx),
            amount: input("30", "30", window, cx),
            by_time: true,
            ramp: input("0", "0", window, cx),
            think: input("0", "0", window, cx),
            cancel: Cancel::default(),
            running: false,
            results: vec![],
            first: None,
            ran: vec![],
            began: chrono::Local::now(),
            flights: Flights::default(),
            names: vec![],
            planned: 0,
            failures_only: false,
            stats: None,
            _task: None,
        }
    }

    pub fn order(&self) -> &[Id] {
        &self.order
    }

    pub fn set_order(&mut self, order: Vec<Id>, cx: &mut Context<Self>) {
        self.order = order;
        self.refresh(cx);
        cx.emit(Arranged);
    }

    /// Put an item before the one numbered `gap`.
    fn put(&mut self, from: usize, gap: usize, cx: &mut Context<Self>) {
        self.gap = None;
        cx.notify();
        if from >= self.items.len() || gap == from || gap == from + 1 {
            return;
        }
        let e = self.items.remove(from);
        self.items.insert(if gap > from { gap - 1 } else { gap }.min(self.items.len()), e);
        self.order = self.items.iter().map(|e| e.req.id.clone()).collect();
        cx.emit(Arranged);
    }

    /// Nothing ran and nothing was chosen, so another folder can take this tab.
    pub fn is_fresh(&self) -> bool {
        !self.running
            && self.order.is_empty()
            && self.results.is_empty()
            && self.stats.is_none()
            && self.items.iter().all(|e| e.on)
    }

    /// Show another folder, with the settings as they are.
    pub fn aim(&mut self, folder: Id, cx: &mut Context<Self>) {
        self.folder = folder;
        self.items.clear();
        self.order.clear();
        self.refresh(cx);
    }

    fn plan(&self, cx: &App) -> Plan {
        let st = state(cx);
        let s = st.read(cx);
        // Take the saved version, so edits made since the tab opened are used.
        let items = self
            .items
            .iter()
            .filter(|e| e.on)
            .map(|e| {
                let r = s.saved(&e.req.id).unwrap_or(&e.req).clone();
                let inh: Inherited = s.collection_of(&r.id).map(|c| c.inherited(&r.id)).unwrap_or_default();
                (r, inh)
            })
            .collect();
        Plan { items, scope: s.scope(&self.folder), defaults: s.settings.http() }
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running {
            self.cancel.cancel();
            return;
        }
        let plan = self.plan(cx);
        if plan.items.is_empty() {
            return toast_err("Tick at least one request to run", window, cx);
        }
        let sent = plan.items.iter().map(|i| &i.0);
        state(cx).update(cx, |s, cx| s.note_past(&self.folder, sent, cx));
        if self.load {
            // Load on someone's live server is worth one extra click.
            let hosts = plan
                .items
                .iter()
                .map(|(r, _)| plan.scope.resolve(&r.url))
                .filter_map(|u| u.split("://").last()?.split(['/', '?']).next().map(str::to_owned))
                .collect::<std::collections::BTreeSet<_>>();
            let local = |h: &String| ["localhost", "127.0.0.1", "[::1]"].iter().any(|l| h.starts_with(l));
            if !hosts.iter().all(local) {
                let this = cx.entity();
                let users = num(&self.users, cx).max(1);
                let list = hosts.into_iter().collect::<Vec<_>>().join(", ");
                return confirm(
                    format!("Send load to {list}?"),
                    "Real traffic goes out. Only test servers you are allowed to.",
                    "Start",
                    window,
                    cx,
                    move |_, cx| {
                        let plan = plan.clone();
                        this.update(cx, |this, cx| this.start_load(plan, users as usize, cx))
                    },
                );
            }
            let users = num(&self.users, cx).max(1) as usize;
            self.start_load(plan, users, cx);
        } else {
            self.start_functional(plan, cx);
        }
    }

    fn start_functional(&mut self, plan: Plan, cx: &mut Context<Self>) {
        let spec = FunctionalSpec {
            iterations: num(&self.iterations, cx).max(1) as usize,
            delay_ms: num(&self.delay, cx),
            stop_on_error: self.stop_on_error,
            parallel: num(&self.parallel, cx).max(1) as usize,
            warm_up: self.warm_up,
            data: self.data.clone(),
        };
        self.results.clear();
        self.first = None;
        self.ran = plan.items.iter().map(|(r, _)| r.clone()).collect();
        self.began = chrono::Local::now();
        self.flights.clear();
        self.names = plan.items.iter().map(|(r, _)| (r.badge().to_owned(), r.name.clone())).collect();
        self.planned = plan.items.len() * spec.iterations;
        self.running = true;
        self.cancel = Cancel::default();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let before = plan.scope.clone();
        let sequential = spec.parallel == 1;
        let run = RT.spawn(functional(plan, spec, self.cancel.clone(), move |e| {
            let _ = tx.send(e);
        }));
        self.tick(cx);
        self._task = Some(cx.spawn(async move |this, cx| {
            while let Some(first) = rx.recv().await {
                let mut batch = vec![first];
                while let Ok(x) = rx.try_recv() {
                    batch.push(x);
                }
                let _ = this.update(cx, |this, cx| {
                    for e in batch {
                        this.take(e, cx);
                    }
                    cx.notify();
                });
            }
            let after = run.await.ok();
            let _ = this.update(cx, |this, cx| {
                this.running = false;
                this.flights.clear();
                this.remember(cx);
                if let (true, true, Some(after)) = (this.keep_vars, sequential, after) {
                    let f = this.folder.clone();
                    state(cx).update(cx, |s, cx| s.apply_scope(&f, &before, &after, cx));
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn take(&mut self, e: Event, cx: &mut Context<Self>) {
        if matches!(e, Event::Done { iteration: 0, item: 0, .. }) {
            self.first = Some(self.results.len());
        }
        let Some((i, x)) = self.flights.track(e) else { return };
        state(cx).update(cx, |s, cx| s.record(x.clone(), None, cx));
        self.results.push((i, x));
    }

    /// Put the run that ended in the history.
    fn remember(&self, cx: &mut Context<Self>) {
        let load = self.stats.as_ref().filter(|_| self.load).map(|s| s.lock().unwrap().clone());
        let (sent, failed, average_ms, lines) = match load {
            Some(s) => {
                let line = |(item, (_, h, errors)): (usize, &(String, Histogram, u64))| RunLine {
                    item,
                    status: 0,
                    ok: *errors == 0,
                    ms: h.mean(),
                };
                let lines = s.per_request.iter().enumerate().filter(|(_, r)| r.1.count() > 0).map(line);
                let n = s.total.count() as usize;
                (n, s.errors as usize, (n > 0).then(|| s.total.mean()), lines.collect())
            }
            None => {
                let line = |(_, x): &(usize, Rc<Exchange>)| {
                    let item = self.ran.iter().position(|r| r.id == x.request_id)?;
                    Some(RunLine { item, status: x.status(), ok: x.ok(), ms: x.timing.total_ms })
                };
                let failed = self.results.iter().filter(|r| !r.1.ok()).count();
                let lines: Vec<_> = self.results.iter().filter_map(line).collect();
                (self.results.len(), failed, self.average(), lines)
            }
        };
        if sent == 0 {
            return;
        }
        let run = RunEntry {
            id: new_id(),
            at: self.began,
            folder: self.folder.clone(),
            name: self.title.clone(),
            load: self.load,
            sent,
            failed,
            average_ms,
            requests: self.ran.clone(),
            lines,
        };
        state(cx).update(cx, |s, cx| s.record_run(run, cx));
    }

    /// The answer that says nothing about speed.
    fn warm(&self) -> Option<usize> {
        self.first.filter(|_| self.warm_up)
    }

    /// Of the times that count.
    fn average(&self) -> Option<f64> {
        let warm = self.warm();
        let counts = self.results.iter().enumerate().filter(|(i, _)| Some(*i) != warm);
        spread(&counts.map(|(_, r)| r.1.timing.total_ms).collect::<Vec<_>>()).map(|s| s.average)
    }

    /// Redraw while something is under way, so its clock runs.
    fn tick(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                let on = this.update(cx, |this, cx| {
                    cx.notify();
                    this.running && !this.load
                });
                if !on.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn start_load(&mut self, plan: Plan, users: usize, cx: &mut Context<Self>) {
        let n = num(&self.amount, cx).max(1);
        let spec = LoadSpec {
            users: users.min(5000),
            load: if self.by_time { Load::Seconds(n) } else { Load::Requests(n as usize) },
            ramp_s: num(&self.ramp, cx),
            think_ms: num(&self.think, cx),
            warm_up: self.warm_up,
        };
        self.ran = plan.items.iter().map(|(r, _)| r.clone()).collect();
        self.began = chrono::Local::now();
        let stats = Arc::new(Mutex::new(LoadStats::default()));
        self.stats = Some(stats.clone());
        self.running = true;
        self.cancel = Cancel::default();
        let run = RT.spawn(api_er_core::runner::load(plan, spec, self.cancel.clone(), stats));
        self._task = Some(cx.spawn(async move |this, cx| {
            loop {
                let done = run.is_finished();
                let alive = this.update(cx, |this, cx| {
                    this.running = !done;
                    if done {
                        this.remember(cx);
                    }
                    cx.notify();
                });
                if done || alive.is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(250)).await;
            }
        }));
        cx.notify();
    }

    fn pick_data(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity();
        pick(PickWhat::Files, window, cx, move |p, w, cx| {
            let Some(p) = p.first() else { return };
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let rows = std::fs::read(p).map_err(Into::into).and_then(|b| read_data(&name, &b));
            match rows {
                Ok(rows) => this.update(cx, |this, cx| {
                    let n = rows.len().max(1).to_string();
                    this.iterations.update(cx, |i, cx| i.set_value(n, w, cx));
                    this.data = rows;
                    this.data_name = Some(name);
                    cx.notify();
                }),
                Err(e) => toast_err(format!("{name}: {e:#}"), w, cx),
            }
        });
    }

    fn setup(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let k = skin(cx);
        let this = cx.entity();
        let field = |label: &'static str, e: &Entity<InputState>| {
            v_flex()
                .gap_1()
                .flex_1()
                .child(div().text_xs().text_color(k.muted).child(label))
                .child(entry(e).small())
        };
        let toggle = |id: &'static str, label: &'static str, on: bool, set: fn(&mut Self, bool)| {
            let this = cx.entity();
            Switch::new(id).small().checked(on).label(label).on_click(move |v, _, cx| {
                this.update(cx, |this, cx| {
                    set(this, *v);
                    cx.notify();
                })
            })
        };
        let pair = || h_flex().gap_2();
        let form = if self.load {
            let t = this.clone();
            v_flex()
                .gap_3()
                .child(
                    pair().child(field("Users at once", &self.users)).child(field("Ramp-up (s)", &self.ramp)),
                )
                .child(h_flex().child(segmented(
                    "until",
                    [(true, "Seconds".into()), (false, "Requests".into())],
                    self.by_time,
                    cx,
                    move |v, _, cx| {
                        t.update(cx, |t, cx| {
                            t.by_time = v;
                            cx.notify();
                        })
                    },
                )))
                .child(
                    pair()
                        .child(field(
                            if self.by_time { "Run for (s)" } else { "Total requests" },
                            &self.amount,
                        ))
                        .child(field("Pause between (ms)", &self.think)),
                )
                .child(div().text_xs().text_color(k.muted).child("1 user sends one after another."))
        } else {
            v_flex()
                .gap_3()
                .child(
                    pair().child(field("Rounds", &self.iterations)).child(field("Delay (ms)", &self.delay)),
                )
                .child(
                    pair().child(field("At the same time", &self.parallel)).child(
                        v_flex()
                            .flex_1()
                            .gap_1()
                            .child(div().text_xs().text_color(k.muted).child("Data file"))
                            .child(
                                Button::new("data")
                                    .outline()
                                    .small()
                                    .label(match &self.data_name {
                                        Some(n) => format!("{n} ({})", self.data.len()),
                                        None => "CSV or JSON".into(),
                                    })
                                    .on_click(cx.listener(|this, _, w, cx| this.pick_data(w, cx))),
                            ),
                    ),
                )
                .child(toggle("stop", "Stop at the first failure", self.stop_on_error, |t, v| {
                    t.stop_on_error = v
                }))
                .child(toggle("keep", "Keep changed variables", self.keep_vars, |t, v| t.keep_vars = v))
        };
        let t = this.clone();
        v_flex()
            .w(rems(19.))
            .flex_none()
            .h_full()
            .gap_4()
            .p_4()
            .border_r_1()
            .border_color(k.border)
            .when(settings(cx).tools.load || self.load, |d| {
                d.child(h_flex().child(segmented(
                    "mode",
                    [(false, "Check".into()), (true, "Load test".into())],
                    self.load,
                    cx,
                    move |v, _, cx| {
                        t.update(cx, |t, cx| {
                            if !t.running {
                                t.load = v;
                                cx.notify();
                            }
                        })
                    },
                )))
            })
            .child(
                // The switches are one list, so they keep one distance.
                v_flex().gap_3().child(form).child(
                    v_flex()
                        .gap_1()
                        .child(toggle("warm", "First request is a warm-up", self.warm_up, |t, v| {
                            t.warm_up = v
                        }))
                        .child(div().text_xs().text_color(k.muted).child(if self.load {
                            "One request goes ahead of the test and is not counted."
                        } else {
                            "Its time is left out of the average."
                        })),
                ),
            )
            .child(
                Button::new("go")
                    .map(|b| if self.running { b.danger() } else { b.primary() })
                    .icon(icon(if self.running { IconName::Square } else { IconName::Play }))
                    .label(if self.running { "Stop" } else { "Start" })
                    .on_click(cx.listener(|this, _, w, cx| this.start(w, cx))),
            )
            .child(self.requests(window, cx))
            .into_any_element()
    }

    /// What runs, from top to bottom. Dragging a request changes when it is its turn.
    fn requests(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let k = skin(cx);
        let count = self.items.len();
        let turns: Rc<Vec<usize>> = Rc::new(
            self.items
                .iter()
                .scan(0, |n, e| {
                    *n += e.on as usize;
                    Some(*n)
                })
                .collect(),
        );
        let rows = uniform_list(
            "items",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range.filter_map(|i| this.request(i, *turns.get(i)?, cx)).collect::<Vec<_>>()
            }),
        );
        let row = window.rem_size() * ITEM;
        let list = self.list.0.borrow().base_handle.clone();
        let gap = self.gap.filter(|_| cx.has_active_drag());
        let line = gap.map(|g| {
            let line = div().absolute().left_0().right_0().h(px(2.)).rounded_full().bg(k.accent);
            let at = row * g as f32 + list.offset().y;
            line.top(at.min(list.bounds().size.height - px(2.)).max(px(0.)))
        });
        div()
            .id("list")
            .relative()
            .flex_1()
            .min_h_0()
            .child(rows.track_scroll(&self.list).size_full())
            .children(line)
            .on_drag_move(cx.listener(move |this, e: &DragMoveEvent<DragRow>, _, cx| {
                let at = e.event.position;
                let gap = (at.y - e.bounds.top() - list.offset().y) / row;
                let gap = gap.round().clamp(0., count as f32) as usize;
                let gap = e.bounds.contains(&at).then_some(gap);
                if this.gap != gap {
                    this.gap = gap;
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|this, d: &DragRow, _, cx| {
                if let Some(gap) = this.gap {
                    this.put(d.from, gap, cx)
                }
            }))
            .test_support()
    }

    /// One of them, with its turn among those that run.
    fn request(&self, i: usize, turn: usize, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let k = skin(cx);
        let e = self.items.get(i)?;
        let this = cx.entity();
        let custom = !self.order.is_empty();
        let drag = DragRow { from: i, name: e.req.name.clone().into() };
        Some(
            h_flex()
                .id(("item", i))
                .w_full()
                .h(rems(ITEM))
                .flex_none()
                .gap_2()
                .text_sm()
                .rounded(px(6.))
                .hover(|d| d.bg(k.raised))
                .child(Checkbox::new(i).small().checked(e.on).on_click(cx.listener(
                    move |this, v: &bool, _, cx| {
                        this.items[i].on = *v;
                        cx.notify();
                    },
                )))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_2()
                        .when(!e.on, |d| d.opacity(0.5))
                        .child(badge(e.req.badge(), cx))
                        .child(div().flex_1().min_w_0().truncate().child(e.req.name.clone())),
                )
                .when(e.on, |d| {
                    d.child(div().flex_none().pr_2().text_xs().text_color(k.muted).child(turn.to_string()))
                })
                .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
                .context_menu(move |m, _, _| {
                    let to = |label, i, f: fn(&mut Self, usize, &mut Context<Self>), at: usize| {
                        let this = this.clone();
                        PopupMenuItem::new(label)
                            .icon(icon(i))
                            .on_click(move |_, _, cx| this.update(cx, |t, cx| f(t, at, cx)))
                    };
                    m.item(to("Run first", IconName::ArrowUpToLine, |t, i, cx| t.put(i, 0, cx), i))
                        .item(to(
                            "Run last",
                            IconName::ArrowDownToLine,
                            |t, i, cx| t.put(i, t.items.len(), cx),
                            i,
                        ))
                        .when(custom, |m| {
                            m.separator().item(to(
                                "Order of the collection",
                                IconName::Undo2,
                                |t, _, cx| t.set_order(vec![], cx),
                                i,
                            ))
                        })
                })
                .test_support(),
        )
    }

    fn functional_results(&self, cx: &mut Context<Self>) -> AnyElement {
        let k = skin(cx);
        if self.results.is_empty() && !self.running {
            return empty(IconName::ListChecks, "Each request shows up here as a dot", cx).into_any_element();
        }
        let good = self.results.iter().filter(|r| r.1.ok()).count();
        let bad = self.results.len() - good;
        let avg = self.average().map_or("–".into(), ms);
        let warm = self.warm().and_then(|i| self.results.get(i)).map(|r| r.1.clone());
        let tests = self.results.iter().flat_map(|r| &r.1.tests);
        let (tp, tn) = tests.fold((0, 0), |(p, n), t| (p + t.passed as usize, n + 1));
        let this = cx.entity();
        let rows: Rc<Vec<(usize, Rc<Exchange>)>> =
            Rc::new(self.results.iter().filter(|r| !self.failures_only || !r.1.ok()).cloned().collect());
        v_flex()
            .size_full()
            .gap_4()
            .p_4()
            .child(
                h_flex()
                    .gap_8()
                    .flex_wrap()
                    .child(tile(good.to_string(), "passed", k.good, cx))
                    .child(tile(bad.to_string(), "failed", if bad > 0 { k.bad } else { k.text }, cx))
                    .when(tn > 0, |d| d.child(tile(format!("{tp}/{tn}"), "tests", k.text, cx)))
                    .child(tile(avg, "average", k.text, cx))
                    .child(div().flex_1())
                    .when(!self.running, |d| {
                        d.child(
                            tool("report", IconName::ArrowDownToLine, "Save report (CSV)")
                                .on_click(cx.listener(|this, _, w, cx| this.save_csv(w, cx))),
                        )
                    })
                    .child(segmented(
                        "show",
                        [(false, "All".into()), (true, "Failed".into())],
                        self.failures_only,
                        cx,
                        move |v, _, cx| {
                            this.update(cx, |t, cx| {
                                t.failures_only = v;
                                cx.notify();
                            })
                        },
                    )),
            )
            // One dot per request, filling up as the run goes.
            .child(h_flex().id("dots").flex_wrap().gap_1().max_h(rems(6.)).overflow_y_scroll().children(
                (0..self.planned.min(1500)).map(|i| {
                    let c = match self.results.get(i) {
                        Some(r) if r.1.ok() => k.good,
                        Some(_) => k.bad,
                        None if i < self.results.len() + self.flights.len() => k.accent,
                        None => k.raised,
                    };
                    div().size(rems(0.62)).rounded(px(3.)).bg(c)
                }),
            ))
            .children(self.running.then(|| self.under_way(cx)))
            .child(
                uniform_list("results", rows.len(), move |range, _, cx| {
                    let k = skin(cx);
                    range
                        .filter_map(|i| {
                            let (iter, x) = rows.get(i)?.clone();
                            let c = if x.ok() { k.good } else { k.bad };
                            let why = x
                                .error
                                .clone()
                                .or_else(|| x.tests.iter().find(|t| !t.passed).map(|t| t.name.clone()))
                                .or_else(|| {
                                    let s = x.steps.iter().find(|s| s.matched == Some(false))?;
                                    Some(format!("{} was not in the reply", s.expect))
                                })
                                .unwrap_or_default();
                            let x2 = x.clone();
                            Some(
                                h_flex()
                                    .id(i)
                                    .w_full()
                                    .h(rems(2.1))
                                    .gap_3()
                                    .px_2()
                                    .rounded(px(6.))
                                    .text_sm()
                                    .cursor_pointer()
                                    .hover(|d| d.bg(k.raised))
                                    .child(
                                        icon(if x.ok() { IconName::Check } else { IconName::X })
                                            .small()
                                            .text_color(c),
                                    )
                                    .child(
                                        div().w(rems(1.8)).text_color(k.muted).child((iter + 1).to_string()),
                                    )
                                    .child(badge(&x.sent.method, cx))
                                    .child(
                                        div().flex_none().max_w(rems(18.)).truncate().child(x.name.clone()),
                                    )
                                    .child(div().flex_1().min_w_0().truncate().text_color(k.bad).child(why))
                                    .when(warm.as_ref().is_some_and(|w| Rc::ptr_eq(w, &x)), |d| {
                                        d.child(
                                            div()
                                                .id("warm-up")
                                                .test_support()
                                                .flex_none()
                                                .text_xs()
                                                .text_color(k.muted)
                                                .child("warm-up"),
                                        )
                                    })
                                    .child(div().text_color(k.muted).child(if x.status() > 0 {
                                        x.status().to_string()
                                    } else {
                                        String::new()
                                    }))
                                    .child(div().w(rems(5.)).text_right().child(ms(x.timing.total_ms)))
                                    .on_click(move |_, w, cx| popup(x2.clone(), w, cx)),
                            )
                        })
                        .collect()
                })
                .flex_1(),
            )
            .into_any_element()
    }

    /// The request that is out right now, and what it is waiting for.
    fn under_way(&self, cx: &App) -> AnyElement {
        let k = skin(cx);
        let line = h_flex()
            .id("under-way")
            .test_support()
            .w_full()
            .gap_3()
            .px_3()
            .py_2()
            .rounded(px(9.))
            .bg(k.accent.opacity(0.1))
            .text_sm()
            .child(mood("under-way", Mood::Busy, 1.6, cx));
        let Some((item, words)) = self.flights.words() else {
            return line.child(div().text_color(k.muted).child("Starting")).into_any_element();
        };
        let (kind, name) = self.names.get(item).cloned().unwrap_or_default();
        let more = self.flights.len() - 1;
        line.child(badge(&kind, cx))
            .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(name))
            .child(div().flex_none().text_color(k.muted).child(words))
            .when(more > 0, |d| {
                d.child(div().flex_none().text_color(k.muted).child(format!("and {more} more")))
            })
            .into_any_element()
    }

    fn save_csv(&self, window: &mut Window, cx: &mut Context<Self>) {
        let q = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
        let mut out = String::from("round,name,method,url,status,ms,ok,error,warm_up\r\n");
        for (at, (i, x)) in self.results.iter().enumerate() {
            out += &format!(
                "{},{},{},{},{},{:.1},{},{},{}\r\n",
                i + 1,
                q(&x.name),
                x.sent.method,
                q(&x.sent.url),
                x.status(),
                x.timing.total_ms,
                x.ok(),
                q(x.error.as_deref().unwrap_or("")),
                self.warm() == Some(at)
            );
        }
        save_file("run.csv", out.into_bytes(), window, cx);
    }

    fn load_results(&self, cx: &mut Context<Self>) -> AnyElement {
        let k = skin(cx);
        let Some(stats) = &self.stats else {
            return empty(IconName::Gauge, "Start to see speed, errors and spread live", cx)
                .into_any_element();
        };
        let s = stats.lock().unwrap().clone();
        if s.warming {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_3()
                .text_color(k.muted)
                .child(mood("warming", Mood::Busy, 3., cx))
                .child("Warming up, the test starts after this answer")
                .into_any_element();
        }
        let muted = |t: &'static str| div().text_sm().font_weight(FontWeight::SEMIBOLD).child(t);
        // The second in progress is incomplete, so leave it out until the end.
        let full = if s.done || s.ticks.len() < 2 { s.ticks.len() } else { s.ticks.len() - 1 };
        let ticks: Vec<Tick> = s.ticks[..full].to_vec();
        let gap = (ticks.len() / 8).max(1);
        let chart = |d: AnyElement| div().h(rems(11.)).w_full().child(d);
        let (blue, orange) = (k.hues[0], k.hues[1]);
        let legend = |c: Hsla, t: &'static str| {
            h_flex()
                .gap_1p5()
                .text_xs()
                .text_color(k.muted)
                .child(div().w(rems(0.8)).h(px(3.)).rounded_full().bg(c))
                .child(t)
        };
        let throughput = AreaChart::new(ticks.clone())
            .id("rps")
            .x(|t: &Tick| SharedString::from(format!("{}s", t.second + 1)))
            .y(|t: &Tick| t.latency.count() as f64)
            .name("Requests")
            .stroke(blue)
            .fill(blue.opacity(0.18))
            .y_axis(true)
            .appear(false)
            .tick_margin(gap)
            .y_tick_format(|v| format!("{v:.0}"))
            .tooltip_value(|_, _, v| format!("{v:.0}/s").into());
        let latency = AreaChart::new(ticks.clone())
            .id("latency")
            .x(|t: &Tick| SharedString::from(format!("{}s", t.second + 1)))
            .y(|t: &Tick| t.latency.percentile(50.))
            .name("Median")
            .stroke(blue)
            .fill(blue.opacity(0.))
            .y(|t: &Tick| t.latency.percentile(95.))
            .name("Slowest 5%")
            .stroke(orange)
            .fill(orange.opacity(0.))
            .y_axis(true)
            .appear(false)
            .tick_margin(gap)
            .y_tick_format(|v| format!("{v:.0}"))
            .tooltip_value(|_, _, v| ms(v).into());
        let spread = BarChart::new(s.total.bars(24))
            .id("spread")
            .band(|b: &(f64, u64)| SharedString::from(format!("{:.0}", b.0)))
            .value(|b: &(f64, u64)| b.1 as f64)
            .name("Requests")
            .fill(move |_, _, _, _| blue)
            .appear(false)
            .tick_margin(4)
            .tooltip_title(|b| format!("from {}", ms(b.0)).into());
        let total = s.total.count().max(1) as f32;
        v_flex()
            .id("load")
            .size_full()
            .overflow_y_scroll()
            .gap_6()
            .p_4()
            .child(
                h_flex()
                    .gap_8()
                    .flex_wrap()
                    .child(tile(format!("{:.0}", s.rps()), "requests / s", k.accent, cx))
                    .child(tile(ms(s.total.percentile(50.)), "median", k.text, cx))
                    .child(tile(ms(s.total.percentile(95.)), "p95", k.text, cx))
                    .child(tile(ms(s.total.percentile(99.)), "p99", k.text, cx))
                    .child(tile(
                        format!("{:.1}%", s.error_rate() * 100.),
                        "errors",
                        if s.errors > 0 { k.bad } else { k.good },
                        cx,
                    ))
                    .child(tile(s.total.count().to_string(), "sent", k.text, cx))
                    .child(tile(format!("{:.0} s", s.elapsed_s), "elapsed", k.text, cx)),
            )
            .child(
                h_flex()
                    .gap_6()
                    .items_start()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(muted("Requests per second"))
                            .child(chart(throughput.into_any_element())),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(
                                h_flex()
                                    .gap_4()
                                    .child(muted("Response time, ms"))
                                    .child(legend(blue, "Median"))
                                    .child(legend(orange, "Slowest 5%")),
                            )
                            .child(chart(latency.into_any_element())),
                    ),
            )
            .child(
                h_flex()
                    .gap_6()
                    .items_start()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(muted("How response times spread, ms"))
                            .child(chart(spread.into_any_element())),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_3()
                            .child(muted("Answers"))
                            .child(h_flex().h(rems(0.9)).gap(px(2.)).children(s.statuses.iter().map(
                                |(c, n)| {
                                    div()
                                        .h_full()
                                        .w(relative(*n as f32 / total))
                                        .min_w(px(3.))
                                        .rounded(px(3.))
                                        .bg(k.status(*c))
                                },
                            )))
                            .child(h_flex().gap_4().flex_wrap().children(s.statuses.iter().map(|(c, n)| {
                                h_flex()
                                    .gap_1p5()
                                    .text_sm()
                                    .child(div().size(rems(0.55)).rounded_full().bg(k.status(*c)))
                                    .child(if *c == 0 { "No answer".into() } else { c.to_string() })
                                    .child(div().text_color(k.muted).child(n.to_string()))
                            })))
                            .children(s.failures.iter().take(5).map(|(why, n)| {
                                h_flex()
                                    .items_start()
                                    .gap_2()
                                    .text_sm()
                                    .child(div().text_color(k.bad).child(format!("{n}×")))
                                    .child(div().flex_1().min_w_0().child(why.clone()))
                            })),
                    ),
            )
            .child(per_request(&s, cx))
            .into_any_element()
    }
}

fn per_request(s: &LoadStats, cx: &App) -> Div {
    let k = skin(cx);
    let cell = |t: String| div().w(rems(5.5)).flex_none().text_right().child(t);
    let row = || h_flex().gap_2().px_2().py_1p5().text_sm().border_b_1().border_color(k.border.opacity(0.5));
    v_flex()
        .child(
            row()
                .text_color(k.muted)
                .child(div().flex_1().child("Request"))
                .children(["Sent", "Average", "Median", "p95", "Max", "Errors"].map(|h| cell(h.into()))),
        )
        .children(s.per_request.iter().map(|(name, h, errors)| {
            row()
                .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                .child(cell(h.count().to_string()))
                .child(cell(ms(h.mean())))
                .child(cell(ms(h.percentile(50.))))
                .child(cell(ms(h.percentile(95.))))
                .child(cell(ms(h.max)))
                .child(cell(errors.to_string()).when(*errors > 0, |d| d.text_color(k.bad)))
        }))
}

/// A number worth reading from across the room.
pub fn tile(value: String, label: &'static str, color: Hsla, cx: &App) -> Div {
    v_flex()
        .child(div().text_2xl().font_weight(FontWeight::BOLD).text_color(color).child(value))
        .child(div().text_xs().text_color(skin(cx).muted).child(label))
}

impl Drop for RunnerView {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl Render for RunnerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.items.is_empty() {
            return empty(IconName::ListChecks, "This folder has no requests to run", cx).into_any_element();
        }
        h_flex()
            .size_full()
            .items_stretch()
            .child(self.setup(window, cx))
            .child(div().flex_1().min_w_0().h_full().child(if self.load {
                self.load_results(cx)
            } else {
                self.functional_results(cx)
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, RunnerView, state};
    use api_er_core::runner::Event;
    use api_er_core::{Exchange, Request, Timing};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, TestAppContext, px, size};

    #[gpui_kit::test]
    fn a_warm_up_stays_out_of_the_average(cx: &mut TestAppContext) {
        crate::window_tests::open("warm-up", cx);
        let mut view = None;
        let w = cx.open_window(size(px(1000.), px(700.)), |window, cx| {
            let v = cx.new(|cx| RunnerView::new("none".into(), window, cx));
            v.update(cx, |v, _| {
                let req = Request { id: "r".into(), ..Default::default() };
                v.ran = vec![req.clone()];
                v.items.push(Entry { req, on: true });
            });
            view = Some(v.clone());
            gpui_kit::base::Root::new(v, window, cx)
        });
        let view = view.unwrap();
        // The first one sent is the second to come back.
        for (iteration, ms) in [(1, 20.), (0, 9000.), (2, 40.)] {
            let x: Exchange = serde_json::from_value(serde_json::json!({
                "id": "x", "request_id": "r", "name": "", "protocol": "http", "at": chrono::Local::now(),
                "sent": api_er_core::Sent::default(), "timing": Timing { total_ms: ms, ..Default::default() },
                "error": null, "response": api_er_core::Response { status: 200, ..Default::default() },
            }))
            .unwrap();
            let done = Event::Done { iteration, item: 0, exchange: Box::new(x) };
            view.update(cx, |v, cx| v.take(done, cx));
        }
        cx.update_window(w.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(view.read(cx).average(), Some(9060. / 3.));
            assert!(window.try_find("warm-up").is_none());
            // Also for a run that is over.
            view.update(cx, |v, cx| {
                v.warm_up = true;
                cx.notify();
            });
            window.render_frame(cx);
            assert_eq!(view.read(cx).average(), Some(30.));
            assert!(window.try_find("warm-up").is_some());
            assert_eq!(state(cx).read(cx).console.len(), 3);

            // The history gets the run with the average that counts.
            view.update(cx, |v, cx| v.remember(cx));
            let run = state(cx).read(cx).runs[0].clone();
            assert_eq!((run.sent, run.failed, run.average_ms, run.lines.len()), (3, 0, Some(30.), 3));
        })
        .unwrap();
    }
}
