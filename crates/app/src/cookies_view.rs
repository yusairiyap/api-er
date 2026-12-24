//! The cookies every request shares, by site: look, add, change, throw away.

use crate::state::state;
use crate::ui::*;
use api_er_core::cookies::Cookie;
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone as _};
use gpui_kit::component::dialog::{DialogAction, DialogFooter};
use gpui_kit::component::switch::Switch;

#[derive(Clone)]
enum Row {
    Site(SharedString, usize),
    Cookie(Rc<Cookie>),
}

pub struct CookiesView {
    find: Entity<InputState>,
    /// Values are dots until someone wants to see them.
    values: bool,
    rows: Vec<Row>,
    count: usize,
    scroll: UniformListScrollHandle,
    _subs: [Subscription; 2],
}

impl CookiesView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let find = input("", "Find a site or a cookie", window, cx);
        let _subs = [
            cx.subscribe(&find, |this, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    this.fill(cx);
                }
            }),
            cx.observe(&state(cx), |this, _, cx| this.fill(cx)),
        ];
        let scroll = UniformListScrollHandle::new();
        let mut v = Self { find, values: false, rows: vec![], count: 0, scroll, _subs };
        v.fill(cx);
        v
    }

    fn fill(&mut self, cx: &mut Context<Self>) {
        let all = state(cx).read(cx).jar.list();
        self.count = all.len();
        let find = self.find.read(cx).value().trim().to_lowercase();
        let hit = |c: &Cookie| c.name.to_lowercase().contains(&find) || c.domain.contains(&find);
        let shown: Vec<Rc<Cookie>> = all.into_iter().filter(|c| hit(c)).map(Rc::new).collect();
        self.rows.clear();
        for site in shown.chunk_by(|a, b| a.domain == b.domain) {
            self.rows.push(Row::Site(site[0].domain.clone().into(), site.len()));
            self.rows.extend(site.iter().cloned().map(Row::Cookie));
        }
        cx.notify();
    }

    fn row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let k = skin(cx);
        let base = h_flex().id(ix).group("cookie").h(rems(2.1)).w_full().px_3().gap_3().text_sm();
        // Over the end of the row, so it takes no room until it is needed.
        let tools = || h_flex().flex_none().invisible().group_hover("cookie", |d| d.visible());
        match self.rows[ix].clone() {
            Row::Site(site, n) => base
                .child(icon(IconName::Globe).small().text_color(k.muted))
                .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(site.clone()))
                .child(div().text_xs().text_color(k.muted).child(n.to_string()))
                .child(div().flex_1())
                .child(tools().child(
                    tool(("clear", ix), IconName::Trash, "Clear this site").xsmall().on_click(
                        move |_, w, cx| {
                            let site = site.clone();
                            confirm(
                                format!("Clear the cookies of {site}?"),
                                "Its requests start without them, as if you were new there.",
                                "Clear",
                                w,
                                cx,
                                move |_, cx| state(cx).update(cx, |s, cx| s.clear_cookies(Some(&site), cx)),
                            )
                        },
                    ),
                ))
                .into_any_element(),
            Row::Cookie(c) => {
                let value =
                    if self.values { c.value.clone() } else { "•".repeat(c.value.chars().count().min(12)) };
                let mut notes = vec![];
                if c.path != "/" {
                    notes.push(c.path.clone());
                }
                if c.secure {
                    notes.push("https".into());
                }
                notes.push(match c.expires {
                    Some(e) => lasts(e),
                    None if c.by_hand => "stays".into(),
                    None => "until api-er closes".into(),
                });
                let (a, b, gone) = (c.clone(), c.clone(), c.clone());
                base.cursor_pointer()
                    .rounded(px(8.))
                    .hover(|d| d.bg(k.raised))
                    .on_click(move |_, w, cx| open(Some((*a).clone()), w, cx))
                    .child(
                        div()
                            .w(relative(0.28))
                            .flex_none()
                            .pl(rems(1.6))
                            .truncate()
                            .font_family(CODE_FONT)
                            .child(c.name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(CODE_FONT)
                            .text_color(k.muted)
                            .child(value),
                    )
                    .child(div().flex_none().text_xs().text_color(k.muted).child(notes.join("  ·  ")))
                    .child(
                        tools()
                            .child(tool(("copy", ix), IconName::Copy, "Copy value").xsmall().on_click(
                                move |_, w, cx| {
                                    cx.stop_propagation();
                                    copy(b.value.clone(), "Value", w, cx)
                                },
                            ))
                            .child(tool(("remove", ix), IconName::X, "Delete").xsmall().on_click(
                                move |_, _, cx| {
                                    cx.stop_propagation();
                                    state(cx).update(cx, |s, cx| s.remove_cookie(&gone, cx))
                                },
                            )),
                    )
                    .test_support()
                    .into_any_element()
            }
        }
    }
}

/// How much longer, in one unit.
fn lasts(end: DateTime<Local>) -> String {
    let left = end - Local::now();
    match (left.num_days(), left.num_hours(), left.num_minutes()) {
        (d, ..) if d > 730 => format!("{} years left", d / 365),
        (d, ..) if d > 1 => format!("{d} days left"),
        (_, h, _) if h > 1 => format!("{h} h left"),
        (.., m) => format!("{} min left", m.max(1)),
    }
}

impl Render for CookiesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let add = |id: &'static str| {
            Button::new(id)
                .icon(icon(IconName::Plus))
                .label("Add cookie")
                .on_click(|_, w, cx| open(None, w, cx))
        };
        if self.count == 0 {
            return empty(IconName::Cookie, "Cookies that servers set show up here, and go back to them", cx)
                .child(add("first").primary())
                .into_any_element();
        }
        let list: AnyElement = if self.rows.is_empty() {
            empty(IconName::Search, "No cookie matches", cx).into_any_element()
        } else {
            uniform_list(
                "cookies",
                self.rows.len(),
                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                    range.map(|ix| this.row(ix, cx)).collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.scroll)
            .size_full()
            .into_any_element()
        };
        v_flex()
            .size_full()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div().flex_1().min_w(rems(10.)).child(
                            entry(&self.find)
                                .small()
                                .cleanable(true)
                                .prefix(icon(IconName::Search).xsmall().text_color(k.muted)),
                        ),
                    )
                    .child(
                        tool(
                            "values",
                            if self.values { IconName::Eye } else { IconName::EyeOff },
                            if self.values { "Hide values" } else { "Show values" },
                        )
                        .selected(self.values)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.values ^= true;
                            cx.notify();
                        })),
                    )
                    .child(tool("clear-all", IconName::Trash, "Clear all cookies").on_click(|_, w, cx| {
                        confirm(
                            "Clear all cookies?".into(),
                            "Every site sees your requests as new. This cannot be undone.",
                            "Clear",
                            w,
                            cx,
                            |_, cx| state(cx).update(cx, |s, cx| s.clear_cookies(None, cx)),
                        )
                    }))
                    .child(add("add").small()),
            )
            .child(div().flex_1().min_h_0().child(list))
            .into_any_element()
    }
}

// ---- add / edit dialog ----------------------------------------------------------

struct Form {
    /// The one being changed.
    was: Option<Cookie>,
    site: Entity<InputState>,
    name: Entity<InputState>,
    value: Entity<InputState>,
    path: Entity<InputState>,
    ends: Entity<InputState>,
    subdomains: bool,
    secure: bool,
    http_only: bool,
    error: Option<&'static str>,
}

const TIME: &str = "%Y-%m-%d %H:%M";

/// A day, or a day and a time.
fn time(text: &str) -> Option<DateTime<Local>> {
    let day = |t: &str| NaiveDate::parse_from_str(t, "%Y-%m-%d").ok()?.and_hms_opt(23, 59, 0);
    let t = NaiveDateTime::parse_from_str(text, TIME).ok().or_else(|| day(text))?;
    Local.from_local_datetime(&t).earliest()
}

pub fn open(was: Option<Cookie>, window: &mut Window, cx: &mut App) {
    let title = if was.is_some() { "Edit cookie" } else { "Add cookie" };
    let form = cx.new(|cx| {
        let c = was.clone().unwrap_or_default();
        let ends = c.expires.map(|e| e.format(TIME).to_string()).unwrap_or_default();
        let value = input(&c.value, "", window, cx);
        value.update(cx, |v, cx| v.set_masked(was.is_some(), window, cx));
        Form {
            site: input(&c.domain, "api.example.com", window, cx),
            name: input(&c.name, "session", window, cx),
            value,
            path: input(&c.path, "/", window, cx),
            ends: input(&ends, "Never, or 2027-01-31 18:00", window, cx),
            subdomains: c.subdomains,
            secure: c.secure,
            http_only: c.http_only,
            error: None,
            was,
        }
    });
    let first = std::cell::Cell::new(true);
    window.open_dialog(cx, move |d, w, cx| {
        if first.replace(false) {
            let f = form.read(cx);
            let to = if f.was.is_some() { &f.value } else { &f.site };
            to.focus_handle(cx).focus(w, cx);
        }
        let f = form.clone();
        d.title(title)
            .w(px(480.))
            .child(form.clone())
            .footer(
                DialogFooter::new()
                    .child(DialogAction::new().child(Button::new("ok").primary().label("Save"))),
            )
            .on_ok(move |_, _, cx| f.update(cx, |f, cx| f.save(cx)))
    });
}

impl Form {
    fn save(&mut self, cx: &mut Context<Self>) -> bool {
        let get = |e: &Entity<InputState>| e.read(cx).value().to_string();
        let ends = get(&self.ends).trim().to_owned();
        let expires = time(&ends);
        let c = Cookie {
            name: get(&self.name),
            value: get(&self.value),
            domain: get(&self.site),
            path: get(&self.path),
            subdomains: self.subdomains,
            expires,
            secure: self.secure,
            http_only: self.http_only,
            by_hand: true,
        };
        let c = if !ends.is_empty() && expires.is_none() {
            Err("Write the end like 2027-01-31 18:00, or leave it empty")
        } else if c.is_over() {
            Err("That end is in the past")
        } else {
            c.checked()
        };
        match c {
            Ok(c) => {
                let was = self.was.clone();
                state(cx).update(cx, |s, cx| s.put_cookie(was.as_ref(), c, cx));
                true
            }
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                false
            }
        }
    }
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let row = |label: &'static str, el: Input| {
            h_flex()
                .gap_3()
                .child(div().w(rems(4.)).flex_none().text_sm().text_color(k.muted).child(label))
                .child(div().flex_1().min_w_0().child(el))
        };
        let switch = |id: &'static str, label: &'static str, on: bool, f: fn(&mut Self, bool)| {
            Switch::new(id).checked(on).label(label).on_click(cx.listener(move |this, v: &bool, _, cx| {
                f(this, *v);
                cx.notify();
            }))
        };
        v_flex()
            .gap_3()
            .child(row("Site", entry(&self.site)))
            .child(row("Name", entry(&self.name)))
            .child(row("Value", entry(&self.value).mask_toggle()))
            .child(row("Path", entry(&self.path)))
            .child(row("Ends", entry(&self.ends)))
            .child(
                v_flex()
                    .gap_2()
                    .pl(rems(4.75))
                    .child(switch("below", "Also for sites below it", self.subdomains, |f, v| {
                        f.subdomains = v
                    }))
                    .child(switch("https", "Only over https", self.secure, |f, v| f.secure = v))
                    .child(switch(
                        "http-only",
                        "Hidden from scripts in a browser",
                        self.http_only,
                        |f, v| f.http_only = v,
                    )),
            )
            .when_some(self.error, |d, e| d.child(div().text_sm().text_color(k.bad).child(e)))
    }
}

#[cfg(test)]
mod tests {
    use super::{lasts, time};
    use chrono::{Duration, Local};

    #[test]
    fn times_are_read_and_told() {
        assert_eq!(time("2027-01-31 18:00").unwrap().format(super::TIME).to_string(), "2027-01-31 18:00");
        assert_eq!(time("2027-01-31").unwrap().format("%H:%M").to_string(), "23:59");
        assert!(time("tomorrow").is_none() && time("").is_none());
        let from_now = |d: Duration| lasts(Local::now() + d + Duration::seconds(5));
        assert_eq!(from_now(Duration::days(800)), "2 years left");
        assert_eq!(from_now(Duration::days(3)), "3 days left");
        assert_eq!(from_now(Duration::hours(5)), "5 h left");
        assert_eq!(from_now(Duration::seconds(3)), "1 min left");
    }
}
