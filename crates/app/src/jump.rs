//! Ctrl+K: type a few letters, land anywhere.

use crate::state::{Go, settings, state};
use crate::ui::*;
use gpui_kit::component::input::{Enter, Escape, MoveDown, MoveUp};

#[derive(Clone)]
enum To {
    Go(Go),
    Env(String),
    Look,
}

#[derive(Clone)]
struct Hit {
    name: String,
    detail: String,
    /// Method for requests.
    method: Option<String>,
    icon: IconName,
    to: To,
}

pub struct Jump {
    text: Entity<InputState>,
    hits: Vec<Hit>,
    at: usize,
    scroll: UniformListScrollHandle,
    _sub: Subscription,
}

pub struct Closed;
impl EventEmitter<Closed> for Jump {}

/// Letters in order, with a bonus for runs and word starts. `None` when missing.
pub fn score(find: &str, text: &str) -> Option<i32> {
    let text = text.to_lowercase();
    if let Some(at) = text.find(find) {
        return Some(1000 - at.min(500) as i32 - (text.len().min(400) / 4) as i32);
    }
    let (mut total, mut run, mut start) = (0, 0, true);
    let mut want = find.chars().filter(|c| !c.is_whitespace()).peekable();
    for c in text.chars() {
        if want.peek() == Some(&c) {
            want.next();
            run += 1;
            total += run + if start { 8 } else { 0 };
        } else {
            run = 0;
        }
        start = !c.is_alphanumeric();
    }
    want.peek().is_none().then_some(total)
}

impl Jump {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = input("", "Jump to a request, environment or setting", window, cx);
        text.focus_handle(cx).focus(window, cx);
        let _sub = cx.subscribe(&text, |this, t, e: &InputEvent, cx| match e {
            InputEvent::Change => this.search(cx),
            InputEvent::Blur if !crate::float::holds(&t.focus_handle(cx), cx) => cx.emit(Closed),
            _ => {}
        });
        let mut j = Self { text, hits: vec![], at: 0, scroll: UniformListScrollHandle::new(), _sub };
        j.search(cx);
        j
    }

    fn all(cx: &App) -> Vec<Hit> {
        let st = state(cx);
        let s = st.read(cx);
        let tools = settings(cx).tools;
        let mut v = vec![];
        for c in &s.collections {
            for r in c.requests(None) {
                v.push(Hit {
                    name: r.name.clone(),
                    detail: c.root.name.clone(),
                    method: Some(r.badge().to_owned()),
                    icon: IconName::Send,
                    to: To::Go(Go::Request(Box::new(r.clone()))),
                });
            }
        }
        for e in &s.environments {
            v.push(Hit {
                name: format!("Use {}", e.name),
                detail: "Environment".into(),
                method: None,
                icon: IconName::Layers,
                to: To::Env(e.id.clone()),
            });
        }
        let mut cmd = |name: &str, icon, to| {
            v.push(Hit { name: name.into(), detail: String::new(), method: None, icon, to })
        };
        if tools.runner {
            cmd("Open runner", IconName::ListChecks, To::Go(Go::Runner(None)));
        }
        if tools.logs {
            cmd("Open logs", IconName::ScrollText, To::Go(Go::Logs));
            for l in &s.log_sets {
                cmd(&l.name, IconName::ScrollText, To::Go(Go::LogSet(l.id.clone())));
            }
        }
        cmd("Cookies", IconName::Cookie, To::Go(Go::Cookies));
        cmd("Globals", IconName::Globe, To::Go(Go::Globals));
        cmd("Import", IconName::Download, To::Go(Go::Import));
        cmd("Export", IconName::Upload, To::Go(Go::Export));
        cmd("Settings", IconName::Settings, To::Go(Go::Settings));
        cmd("About api-er", IconName::Info, To::Go(Go::About));
        cmd("Switch light and dark", IconName::SunMoon, To::Look);
        v
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let find = self.text.read(cx).value().trim().to_lowercase();
        let mut scored: Vec<(i32, Hit)> = Self::all(cx)
            .into_iter()
            .filter_map(|h| {
                if find.is_empty() {
                    return Some((0, h));
                }
                let by_url = match &h.to {
                    To::Go(Go::Request(r)) => score(&find, &r.url).map(|s| s / 2),
                    _ => None,
                };
                score(&find, &h.name).max(by_url).map(|s| (s, h))
            })
            .collect();
        scored.sort_by_key(|s| -s.0);
        self.hits = scored.into_iter().map(|s| s.1).collect();
        self.at = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let n = self.hits.len() as isize;
        if n > 0 {
            self.at = (self.at as isize + by).rem_euclid(n) as usize;
            self.scroll.scroll_to_item(self.at, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn open(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(h) = self.hits.get(i).cloned() {
            match h.to {
                To::Go(g) => state(cx).update(cx, |s, cx| s.go(g, cx)),
                To::Env(id) => crate::settings_view::edit(cx, |s| s.active_env = Some(id)),
                To::Look => flip_look(cx),
            }
        }
        cx.emit(Closed);
    }
}

pub fn flip_look(cx: &mut App) {
    use api_er_core::store::Look;
    let to = if skin(cx).dark { Look::Light } else { Look::Dark };
    crate::settings_view::edit(cx, |s| s.look = to);
}

impl Render for Jump {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let n = self.hits.len();
        v_flex()
            .id("jump")
            .occlude()
            .w(rems(38.))
            .p_2()
            .gap_2()
            .rounded(px(14.))
            .bg(k.surface)
            .border_1()
            .border_color(k.border)
            .shadow_lg()
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                this.step(-1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                this.step(1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &Enter, _, cx| {
                this.open(this.at, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|_, _: &Escape, _, cx| {
                cx.emit(Closed);
                cx.stop_propagation();
            }))
            .child(entry(&self.text).appearance(false).prefix(icon(IconName::Search).text_color(k.muted)))
            .when(n == 0, |d| {
                d.child(div().p_4().text_sm().text_color(k.muted).child("Nothing by that name"))
            })
            .child(
                uniform_list(
                    "hits",
                    n,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .filter_map(|i| {
                                let h = this.hits.get(i)?.clone();
                                Some(
                                    h_flex()
                                        .id(i)
                                        .w_full()
                                        .h(rems(2.2))
                                        .px_3()
                                        .gap_3()
                                        .rounded(px(8.))
                                        .cursor_pointer()
                                        .map(|d| {
                                            if i == this.at {
                                                d.bg(k.accent.opacity(0.18))
                                            } else {
                                                d.hover(|d| d.bg(k.raised))
                                            }
                                        })
                                        .child(match &h.method {
                                            Some(m) => badge(m, cx),
                                            None => div()
                                                .w(rems(2.3))
                                                .child(icon(h.icon).small().text_color(k.muted)),
                                        })
                                        .child(div().flex_1().min_w_0().truncate().child(h.name))
                                        .child(div().text_sm().text_color(k.muted).child(h.detail))
                                        // Mouse down, because the click takes focus and closes us.
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| this.open(i, cx)),
                                        ),
                                )
                            })
                            .collect()
                    }),
                )
                .track_scroll(&self.scroll)
                .h(rems(2.2 * n.min(9) as f32)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::score;

    #[test]
    fn ranks_exact_over_scattered() {
        assert!(score("order", "Create order") > score("order", "Other odd renderer"));
        assert!(score("co", "Create order").is_some());
        assert_eq!(score("xyz", "Create order"), None);
    }
}
