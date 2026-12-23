//! Send the same request many times: how long it takes on average, and every answer to look at.

use crate::mood::{Mood, mood};
use crate::runner_view::{Flights, tile};
use crate::state::{settings, state};
use crate::ui::*;
use api_er_core::runner::*;
use api_er_core::vars::Scope;
use api_er_core::{Exchange, Request};

/// More than this belongs in a load test.
const MOST: usize = 1000;

/// An answer to look at.
pub struct Picked(pub Rc<Exchange>);
/// Started or ended: the Send button and the tab care.
pub struct Turned;
pub struct Dismissed;

pub struct Repeat {
    times: Entity<InputState>,
    parallel: Entity<InputState>,
    delay: Entity<InputState>,
    cancel: Cancel,
    pub running: bool,
    planned: usize,
    /// The first answer only wakes the server up, its time does not count.
    warm: bool,
    results: Vec<Rc<Exchange>>,
    flights: Flights,
    /// The one on show. Follows the latest until someone picks one.
    front: usize,
    chosen: bool,
    scroll: UniformListScrollHandle,
    _task: Option<Task<()>>,
}

impl EventEmitter<Picked> for Repeat {}
impl EventEmitter<Turned> for Repeat {}
impl EventEmitter<Dismissed> for Repeat {}

fn num(e: &Entity<InputState>, cx: &App) -> usize {
    e.read(cx).value().trim().parse().unwrap_or(0)
}

impl Repeat {
    pub fn new(times: usize, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            times: input(&times.to_string(), "10", window, cx),
            parallel: input("1", "1", window, cx),
            delay: input("0", "0", window, cx),
            cancel: Cancel::default(),
            running: false,
            planned: 0,
            warm: false,
            results: vec![],
            flights: Flights::default(),
            front: 0,
            chosen: false,
            scroll: UniformListScrollHandle::new(),
            _task: None,
        }
    }

    pub fn set_times(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.times.update(cx, |t, cx| t.set_value(n.to_string(), window, cx));
    }

    pub fn stop(&self) {
        self.cancel.cancel();
    }

    /// Send what is in `plan`, one request, as often as asked.
    pub fn start(&mut self, plan: Plan, cx: &mut Context<Self>) {
        let Some((req, _)) = plan.items.first().cloned() else { return };
        let times = num(&self.times, cx).clamp(1, MOST);
        // Of one there would be nothing left to count.
        self.warm = settings(cx).warm_up && times > 1;
        let spec = FunctionalSpec {
            iterations: times,
            delay_ms: num(&self.delay, cx) as u64,
            stop_on_error: false,
            parallel: num(&self.parallel, cx).clamp(1, 100),
            warm_up: self.warm,
            data: vec![],
        };
        self.cancel.cancel();
        self.cancel = Cancel::default();
        self.planned = spec.iterations;
        self.results.clear();
        self.flights.clear();
        (self.running, self.front, self.chosen) = (true, 0, false);
        let before = (spec.parallel == 1).then(|| plan.scope.clone());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let run = RT.spawn(functional(plan, spec, self.cancel.clone(), move |e| {
            let _ = tx.send(e);
        }));
        self._task = Some(cx.spawn(async move |this, cx| {
            while let Some(first) = rx.recv().await {
                let mut batch = vec![first];
                while let Ok(e) = rx.try_recv() {
                    batch.push(e);
                }
                let _ = this.update(cx, |this, cx| this.take(batch, &req, cx));
            }
            let after = run.await.ok();
            let _ = this.update(cx, |this, cx| this.end(&req, before, after, cx));
        }));
        self.tick(cx);
        cx.emit(Turned);
        cx.notify();
    }

    fn take(&mut self, batch: Vec<Event>, req: &Request, cx: &mut Context<Self>) {
        let had = self.results.len();
        for e in batch {
            let Some((_, x)) = self.flights.track(e) else { continue };
            // Once in the history is enough for all of them.
            let once = self.results.is_empty().then_some(req);
            state(cx).update(cx, |s, cx| s.record(x.clone(), once, cx));
            self.results.push(x);
        }
        if self.results.len() > had && !self.chosen {
            self.front = self.results.len() - 1;
            self.scroll.scroll_to_item(self.front, ScrollStrategy::Top);
            cx.emit(Picked(self.results[self.front].clone()));
        }
        cx.notify();
    }

    fn end(&mut self, req: &Request, before: Option<Scope>, after: Option<Scope>, cx: &mut Context<Self>) {
        self.running = false;
        self.flights.clear();
        if let (Some(before), Some(after)) = (before, after) {
            state(cx).update(cx, |s, cx| s.apply_scope(&req.id, &before, &after, cx));
        }
        cx.emit(Turned);
        cx.notify();
    }

    /// Redraw while it runs, for the clock.
    fn tick(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                let on = this.update(cx, |this, cx| {
                    cx.notify();
                    this.running
                });
                if !on.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn pick(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(x) = self.results.get(ix) {
            (self.front, self.chosen) = (ix, true);
            cx.emit(Picked(x.clone()));
            cx.notify();
        }
    }

    /// The numbers over the answers.
    pub fn summary(&self, cx: &mut Context<Self>) -> AnyElement {
        let k = skin(cx);
        let bad = self.results.iter().filter(|x| !x.ok()).count();
        // Without an answer there is no response time to speak of.
        let answered = self.results.iter().skip(self.warm as usize).filter(|x| x.response.is_some());
        let s = spread(&answered.map(|x| x.timing.total_ms).collect::<Vec<_>>());
        let time = |f: fn(&Spread) -> f64| s.as_ref().map_or("–".to_owned(), |s| ms(f(s)));
        let field = |label: &'static str, e: &Entity<InputState>, wide: f32| {
            v_flex()
                .w(rems(wide))
                .gap_0p5()
                .child(div().text_xs().text_color(k.muted).child(label))
                .child(entry(e).xsmall())
        };
        let done = self.results.len();
        h_flex()
            .id("repeat")
            .test_support()
            .w_full()
            .flex_none()
            .gap_6()
            .px_4()
            .py_2()
            .flex_wrap()
            .border_b_1()
            .border_color(k.border)
            .child(tile(time(|s| s.average), "average", k.accent, cx))
            .child(tile(time(|s| s.median), "median", k.text, cx))
            .child(tile(time(|s| s.min), "fastest", k.text, cx))
            .child(tile(time(|s| s.max), "slowest", k.text, cx))
            .child(tile(bad.to_string(), "failed", if bad > 0 { k.bad } else { k.text }, cx))
            .child(tile(format!("{done}/{}", self.planned), "answered", k.text, cx))
            .child(div().flex_1())
            .child(field("Times", &self.times, 4.))
            .child(field("At the same time", &self.parallel, 7.))
            .child(field("Delay (ms)", &self.delay, 5.))
            .child(tool("dismiss", IconName::X, "Back to one answer").on_click(cx.listener(
                |this, _, _, cx| {
                    this.stop();
                    cx.emit(Dismissed)
                },
            )))
            .into_any_element()
    }
}

/// One row for each answer, its time as a bar against the slowest.
impl Render for Repeat {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let warm = self.warm;
        let slowest = self.results.iter().skip(warm as usize).map(|x| x.timing.total_ms).fold(1., f64::max);
        let list = uniform_list(
            "sends",
            self.results.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let k = skin(cx);
                range
                    .filter_map(|i| {
                        let x = this.results.get(i)?;
                        let color = if x.ok() { k.good } else { k.bad };
                        let part = (x.timing.total_ms / slowest) as f32;
                        let status = match x.status() {
                            0 if x.ok() => "OK".into(),
                            0 => "Failed".into(),
                            s => s.to_string(),
                        };
                        Some(
                            h_flex()
                                .id(("send", i))
                                .test_support()
                                .w_full()
                                .h(rems(2.))
                                .px_2()
                                .gap_2()
                                .text_sm()
                                .rounded(px(6.))
                                .cursor_pointer()
                                .map(|d| {
                                    if i == this.front {
                                        d.bg(k.accent.opacity(0.16))
                                    } else {
                                        d.hover(|d| d.bg(k.raised))
                                    }
                                })
                                .child(div().w(rems(2.)).text_color(k.muted).child((i + 1).to_string()))
                                .child(div().w(rems(2.8)).text_color(color).child(status))
                                .child(if warm && i == 0 {
                                    let el = div().id("warm-up").flex_1().text_xs().text_color(k.muted);
                                    el.child("warm-up").test_support().into_any_element()
                                } else {
                                    let bar = div()
                                        .h_full()
                                        .w(relative(part.clamp(0.02, 1.)))
                                        .rounded_full()
                                        .bg(color.opacity(0.7));
                                    let all = div().flex_1().h(rems(0.4)).rounded_full().bg(k.raised);
                                    all.child(bar).into_any_element()
                                })
                                .child(
                                    div().w(rems(4.4)).flex_none().text_right().child(ms(x.timing.total_ms)),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| this.pick(i, cx))),
                        )
                    })
                    .collect()
            }),
        );
        let busy = self.running.then(|| {
            let words = self.flights.words().map_or("Starting".into(), |w| w.1);
            h_flex()
                .flex_none()
                .gap_2()
                .px_2()
                .py_1p5()
                .text_xs()
                .text_color(k.muted)
                .child(mood("repeat", Mood::Busy, 1.2, cx))
                .child(div().min_w_0().truncate().child(words))
        });
        v_flex()
            .size_full()
            .p_1()
            .child(list.track_scroll(&self.scroll).flex_1().min_h_0())
            .children(busy)
            .border_r_1()
            .border_color(k.border)
            .relative()
            .vertical_scrollbar(&self.scroll)
    }
}

impl Drop for Repeat {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::{Picked, Repeat, state};
    use api_er_core::runner::Event;
    use api_er_core::send::Progress;
    use api_er_core::{Exchange, Request, Timing};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, ParentElement as _, Styled as _, TestAppContext, px, size};
    use std::rc::Rc;

    #[gpui_kit::test]
    fn follows_the_latest_until_one_is_picked(cx: &mut TestAppContext) {
        let w = crate::window_tests::open("repeat", cx);
        let made = cx.update_window(w, |_, window, cx| cx.new(|cx| Repeat::new(3, window, cx)));
        let r = made.unwrap();
        let seen = Rc::new(std::cell::RefCell::new(vec![]));
        let s = seen.clone();
        cx.update(|cx| {
            cx.subscribe(&r, move |_, x: &Picked, _| s.borrow_mut().push(x.0.timing.total_ms)).detach()
        });
        let req = Request::default();
        let mut send = |ms: f64| {
            let x: Exchange = serde_json::from_value(serde_json::json!({
                "id": "x", "request_id": "r", "name": "", "protocol": "http", "at": chrono::Local::now(),
                "sent": api_er_core::Sent::default(), "timing": Timing { total_ms: ms, ..Default::default() },
                "error": null, "response": api_er_core::Response { status: 200, ..Default::default() },
            }))
            .unwrap();
            let start = Event::Started { iteration: 0, item: 0, progress: Progress::default() };
            let done = Event::Done { iteration: 0, item: 0, exchange: Box::new(x) };
            r.update(cx, |r, cx| r.take(vec![start, done], &req, cx));
        };
        send(10.);
        send(30.);
        r.update(cx, |r, cx| r.pick(0, cx));
        r.update(cx, |r, cx| {
            assert_eq!((r.front, r.flights.len()), (0, 0));
            // All in the console, but one line in the history.
            let s = state(cx);
            assert_eq!((s.read(cx).console.len(), s.read(cx).history.len()), (2, 1));
        });
        assert_eq!(*seen.borrow(), [10., 30., 10.]);

        // Both parts draw, and a row picks its answer.
        struct Both(gpui_kit::Entity<Repeat>);
        impl gpui_kit::Render for Both {
            fn render(
                &mut self,
                _: &mut gpui_kit::Window,
                cx: &mut gpui_kit::Context<Self>,
            ) -> impl gpui_kit::IntoElement {
                let top = self.0.update(cx, |r, cx| r.summary(cx));
                gpui_kit::component::v_flex().size_full().child(top).child(self.0.clone())
            }
        }
        let both = r.clone();
        let w = cx.open_window(size(px(900.), px(500.)), |window, cx| {
            let both = cx.new(|_| Both(both));
            gpui_kit::base::Root::new(both, window, cx)
        });
        cx.update_window(w.into(), |_, window, cx| {
            window.render_frame(cx);
            window.find("repeat");
            window.click(("send", 1usize), cx);
        })
        .unwrap();
        assert_eq!(*seen.borrow(), [10., 30., 10., 30.]);
    }
}
