//! The time a query covers: the last so long, or from one moment to another.

use crate::state::settings;
use crate::ui::*;
use api_er_core::logs::Every;
use api_er_core::span::Span;
use chrono::{Datelike as _, Days, Local, Months, NaiveDate, NaiveTime, TimeZone as _};
use gpui_kit::component::input::{Enter, Escape};

/// The quick ones, in minutes.
const PRESETS: [(u32, &str); 8] = [
    (5, "5 min"),
    (15, "15 min"),
    (30, "30 min"),
    (60, "1 h"),
    (180, "3 h"),
    (720, "12 h"),
    (1440, "1 d"),
    (10080, "7 d"),
];

const UNITS: [(u32, &str); 3] = [(1, "Minutes"), (60, "Hours"), (1440, "Days")];

type Picked = Rc<dyn Fn(Option<Span>, &mut Window, &mut App)>;

/// What the card starts with and offers.
pub struct Offer {
    pub now: Option<Span>,
    /// How often to refresh is chosen here too.
    pub refresh: bool,
    /// There is something to go back to, which is picked as `None`.
    pub reset: bool,
    /// Which logs the time is for, when it is not for all of them.
    pub note: Option<String>,
}

pub struct RangeCard {
    offer: Offer,
    absolute: bool,
    number: Entity<InputState>,
    unit: u32,
    /// The first and last day picked. One day alone waits for the other.
    days: (NaiveDate, Option<NaiveDate>),
    /// The first of the month on screen.
    month: NaiveDate,
    from: Entity<InputState>,
    to: Entity<InputState>,
    error: Option<&'static str>,
    focus: FocusHandle,
    on: Picked,
}

impl EventEmitter<DismissEvent> for RangeCard {}

pub fn open(
    spot: Spot,
    offer: Offer,
    on: impl Fn(Option<Span>, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let back = window.focused(cx);
    let card = cx.new(|cx| RangeCard::new(offer, Rc::new(on), window, cx));
    crate::float::show(card, spot, back, cx);
}

/// The two moments picked, as Unix seconds. The last minute is all of it.
pub fn between(first: NaiveDate, last: NaiveDate, from: &str, to: &str) -> Result<Span, &'static str> {
    let time = |t: &str| NaiveTime::parse_from_str(t.trim(), "%H:%M").map_err(|_| "Times are like 09:30");
    let at = |d: NaiveDate, t: NaiveTime| {
        Local.from_local_datetime(&d.and_time(t)).earliest().map(|m| m.timestamp()).ok_or("No such time")
    };
    let (a, b) = (at(first, time(from)?)?, at(last, time(to)?)? + 59);
    if b <= a { Err("It ends before it starts") } else { Ok(Span::Between(a, b)) }
}

impl RangeCard {
    fn new(offer: Offer, on: Picked, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let today = Local::now().date_naive();
        let (mut first, mut last, mut from, mut to) = (today, today, "00:00".to_owned(), "23:59".to_owned());
        let (mut minutes, absolute) = (15, matches!(offer.now, Some(Span::Between(..))));
        match offer.now {
            Some(Span::Last(m)) => minutes = m.max(1),
            Some(Span::Between(a, b)) => {
                let at = |s: i64| Local.timestamp_opt(s, 0).earliest().unwrap_or_default();
                (first, last) = (at(a).date_naive(), at(b).date_naive());
                (from, to) = (at(a).format("%H:%M").to_string(), at(b).format("%H:%M").to_string());
            }
            None => {}
        }
        let unit = UNITS.iter().rev().find(|u| minutes % u.0 == 0).map_or(1, |u| u.0);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            offer,
            absolute,
            number: input(&(minutes / unit).to_string(), "15", window, cx),
            unit,
            days: (first, Some(last)),
            month: last.with_day(1).unwrap_or(last),
            from: input(&from, "00:00", window, cx),
            to: input(&to, "23:59", window, cx),
            error: None,
            focus,
            on,
        }
    }

    fn pick(&mut self, span: Option<Span>, window: &mut Window, cx: &mut Context<Self>) {
        (self.on)(span, window, cx);
        cx.emit(DismissEvent);
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let read = |e: &Entity<InputState>| e.read(cx).value().to_string();
        let picked = if self.absolute {
            let (a, b) = self.days;
            between(a, b.unwrap_or(a), &read(&self.from), &read(&self.to))
        } else {
            match read(&self.number).trim().parse::<u32>() {
                Ok(n) if n > 0 => Ok(Span::Last(n.saturating_mul(self.unit))),
                _ => Err("How many?"),
            }
        };
        match picked {
            Ok(s) => self.pick(Some(s), window, cx),
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }

    /// A day was clicked: the first of a range, or the other end of it.
    fn day(&mut self, d: NaiveDate, cx: &mut Context<Self>) {
        self.days = match self.days {
            (a, None) => (a.min(d), Some(a.max(d))),
            _ => (d, None),
        };
        self.error = None;
        cx.notify();
    }

    fn turn(&mut self, forward: bool, cx: &mut Context<Self>) {
        let one = Months::new(1);
        let to =
            if forward { self.month.checked_add_months(one) } else { self.month.checked_sub_months(one) };
        self.month = to.unwrap_or(self.month);
        cx.notify();
    }

    /// The month on screen, six weeks from the Sunday before it.
    fn calendar(&self, cx: &mut Context<Self>) -> Div {
        let k = skin(cx);
        let today = Local::now().date_naive();
        let first = self.month - Days::new(self.month.weekday().num_days_from_sunday().into());
        let (from, to) = (self.days.0, self.days.1.unwrap_or(self.days.0));
        let cell = || div().flex_1().flex().items_center().justify_center().h(rems(1.7));
        let week = |w: u64, cx: &mut Context<Self>| {
            h_flex().children((0..7).map(|i| {
                let n = w * 7 + i;
                let d = first + Days::new(n);
                let (end, within) = (d == from || d == to, d > from && d < to);
                cell()
                    .id(("day", n as usize))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(d.month() != self.month.month(), |c| c.text_color(k.muted.opacity(0.6)))
                    .when(d == today, |c| c.font_weight(FontWeight::BOLD).text_color(k.accent))
                    .when(within, |c| c.bg(k.accent.opacity(0.14)))
                    .map(|c| {
                        if end {
                            c.bg(k.accent.opacity(0.4)).text_color(k.text)
                        } else {
                            c.hover(|c| c.bg(k.raised))
                        }
                    })
                    .child(d.day().to_string())
                    .on_click(cx.listener(move |this, _, _, cx| this.day(d, cx)))
                    .test_support()
            }))
        };
        let step = |id: &'static str, i: IconName, tip: &'static str, forward: bool| {
            tool(id, i, tip).xsmall().on_click(cx.listener(move |this, _, _, cx| this.turn(forward, cx)))
        };
        let header = h_flex()
            .justify_between()
            .child(step("month-back", IconName::ChevronLeft, "Month before", false))
            .child(div().font_weight(FontWeight::MEDIUM).child(self.month.format("%B %Y").to_string()))
            .child(step("month-on", IconName::ChevronRight, "Month after", true));
        let names = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"];
        let names = names.map(|n| cell().text_xs().text_color(k.muted).child(n));
        let weeks: Vec<_> = (0..6).map(|w| week(w, cx)).collect();
        v_flex().gap_0p5().child(header).child(h_flex().children(names)).children(weeks)
    }

    fn pill(&self, id: (&'static str, usize), name: &'static str, on: bool, cx: &App) -> Stateful<Div> {
        let k = skin(cx);
        div()
            .id(id)
            .px_2p5()
            .py_1()
            .rounded(px(7.))
            .cursor_pointer()
            .border_1()
            .border_color(if on { k.accent } else { k.border })
            .when(on, |d| d.bg(k.accent.opacity(0.16)))
            .hover(|d| d.bg(k.raised))
            .child(name)
    }
}

impl Render for RangeCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let me = cx.entity();
        let body = if self.absolute {
            let field = |name: &'static str, e: &Entity<InputState>| {
                h_flex()
                    .gap_2()
                    .child(div().text_color(k.muted).child(name))
                    .child(div().w(rems(5.)).child(entry(e).small()))
            };
            v_flex()
                .gap_2()
                .child(self.calendar(cx))
                .child(h_flex().gap_4().child(field("From", &self.from)).child(field("To", &self.to)))
        } else {
            let presets = PRESETS.iter().enumerate().map(|(i, (m, name))| {
                let on = self.offer.now == Some(Span::Last(*m));
                self.pill(("preset", i), name, on, cx)
                    .on_click(cx.listener(move |this, _, w, cx| this.pick(Some(Span::Last(*m)), w, cx)))
                    .test_support()
            });
            let t = me.clone();
            v_flex().gap_2().child(h_flex().gap_1p5().flex_wrap().children(presets)).child(
                h_flex().gap_2().child(div().w(rems(4.)).child(entry(&self.number).small())).child(
                    segmented(
                        "unit",
                        UNITS.map(|(u, name)| (u, name.into())),
                        self.unit,
                        cx,
                        move |u, _, cx| {
                            t.update(cx, |t, cx| {
                                t.unit = u;
                                cx.notify();
                            })
                        },
                    ),
                ),
            )
        };
        let every = settings(cx).log_every;
        let t = me.clone();
        v_flex()
            .id("range-card")
            .test_support()
            .track_focus(&self.focus)
            .occlude()
            .w(rems(21.))
            .p_3()
            .gap_3()
            .rounded(px(12.))
            .bg(k.surface)
            .border_1()
            .border_color(k.border)
            .shadow_md()
            .text_sm()
            .text_color(k.text)
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(DismissEvent)))
            .capture_action(cx.listener(|_, _: &Escape, _, cx| {
                cx.stop_propagation();
                cx.emit(DismissEvent)
            }))
            .capture_action(cx.listener(|this, _: &Enter, w, cx| {
                cx.stop_propagation();
                this.apply(w, cx)
            }))
            .children(
                self.offer.note.clone().map(|note| {
                    div().id("range-note").text_xs().text_color(k.muted).child(note).test_support()
                }),
            )
            .child(h_flex().child(segmented(
                "range-kind",
                [(false, "Relative".into()), (true, "Absolute".into())],
                self.absolute,
                cx,
                move |v, _, cx| {
                    t.update(cx, |t, cx| {
                        (t.absolute, t.error) = (v, None);
                        cx.notify();
                    })
                },
            )))
            .child(body)
            .children(self.error.map(|e| div().text_color(k.bad).child(e)))
            .child(
                h_flex()
                    .justify_between()
                    .child(if self.offer.reset {
                        div().child(
                            Button::new("range-reset")
                                .ghost()
                                .small()
                                .label("Reset")
                                .tip("Each log covers what it says itself")
                                .on_click(cx.listener(|this, _, w, cx| this.pick(None, w, cx))),
                        )
                    } else {
                        div()
                    })
                    .child(
                        Button::new("range-apply")
                            .primary()
                            .small()
                            .label("Apply")
                            .on_click(cx.listener(|this, _, w, cx| this.apply(w, cx))),
                    ),
            )
            .when(self.offer.refresh, |d| {
                let choices = crate::logs_view::EVERY.iter().enumerate().map(|(i, (e, name, _))| {
                    let e: Every = *e;
                    self.pill(("every", i), name, e == every, cx).text_xs().on_click(cx.listener(
                        move |_, _, _, cx| {
                            crate::settings_view::edit(cx, |s| s.log_every = e);
                            cx.notify();
                        },
                    ))
                });
                d.child(
                    v_flex()
                        .gap_1p5()
                        .pt_2()
                        .border_t_1()
                        .border_color(k.border)
                        .child(div().text_xs().text_color(k.muted).child(match self.offer.now {
                            Some(Span::Between(..)) => "A fixed time does not refresh by itself",
                            _ => "Refresh",
                        }))
                        .child(h_flex().gap_1().flex_wrap().children(choices)),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::between;
    use api_er_core::span::Span;

    #[test]
    fn a_range_needs_times_and_an_order() {
        let day = "2026-03-04".parse().unwrap();
        let Ok(Span::Between(a, b)) = between(day, day, "09:00", "09:00") else { panic!() };
        assert_eq!(b - a, 59, "a minute is all of it");
        assert!(between(day, day, "10:00", "09:00").is_err());
        assert!(between(day, day, "", "09:00").is_err());
        assert!(between(day, day.succ_opt().unwrap(), "10:00", "09:00").is_ok());
    }
}
