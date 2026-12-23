//! The menu under the environment's name: type a part of a name, pick one.

use crate::settings_view::edit;
use crate::state::state;
use crate::ui::*;
use api_er_core::Id;
use gpui_kit::component::input::{Enter, Escape, MoveDown, MoveUp};

const ROW: f32 = 2.;

#[derive(Clone)]
enum To {
    /// `None` for no environment.
    Use(Option<Id>),
    /// The variables of the one in use, or a first environment.
    Edit,
}

pub struct EnvMenu {
    find: Entity<InputState>,
    rows: Vec<(String, To)>,
    at: usize,
    scroll: UniformListScrollHandle,
    /// Had the keyboard before.
    back: Option<FocusHandle>,
    _sub: Subscription,
}

impl EventEmitter<DismissEvent> for EnvMenu {}

pub fn open(spot: Spot, window: &mut Window, cx: &mut App) {
    let back = window.focused(cx);
    let m = cx.new(|cx| EnvMenu::new(back.clone(), window, cx));
    crate::float::show(m, spot, back, cx);
}

impl EnvMenu {
    fn new(back: Option<FocusHandle>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let find = input("", "Find an environment", window, cx);
        find.focus_handle(cx).focus(window, cx);
        let _sub = cx.subscribe(&find, |this, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                this.search(cx)
            }
        });
        let mut m = Self { find, rows: vec![], at: 0, scroll: UniformListScrollHandle::new(), back, _sub };
        m.search(cx);
        m
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let find = self.find.read(cx).value().trim().to_lowercase();
        let st = state(cx);
        let s = st.read(cx);
        let on = s.active_env().map(|e| e.id.clone());
        let mut hits: Vec<_> =
            s.environments.iter().filter_map(|e| Some((crate::jump::score(&find, &e.name)?, e))).collect();
        if !find.is_empty() {
            hits.sort_by_key(|h| -h.0);
        }
        self.rows = hits.into_iter().map(|(_, e)| (e.name.clone(), To::Use(Some(e.id.clone())))).collect();
        self.at = 0;
        if find.is_empty() {
            self.rows.insert(0, ("No environment".into(), To::Use(None)));
            // Starts on the one in use.
            let used = |r: &(String, To)| matches!(&r.1, To::Use(id) if *id == on);
            self.at = self.rows.iter().position(used).unwrap_or(0);
            self.rows
                .push((if on.is_some() { "Edit variables" } else { "New environment" }.into(), To::Edit));
        }
        self.scroll.scroll_to_item(self.at, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if !self.rows.is_empty() {
            self.at = (self.at as isize + by).rem_euclid(self.rows.len() as isize) as usize;
            self.scroll.scroll_to_item(self.at, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.focus_handle(cx).is_focused(window)
            && let Some(b) = &self.back
        {
            b.focus(window, cx);
        }
        cx.emit(DismissEvent);
    }

    fn pick(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, to)) = self.rows.get(i).cloned() else { return };
        self.close(window, cx);
        match to {
            To::Use(id) => edit(cx, |s| s.active_env = id),
            To::Edit if state(cx).read(cx).active_env().is_some() => edit(cx, |s| s.vars_open = true),
            To::Edit => window.defer(cx, crate::sidebar::new_environment),
        }
    }
}

impl Render for EnvMenu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let n = self.rows.len();
        let on = state(cx).read(cx).active_env().map(|e| e.id.clone());
        let list = uniform_list(
            "environments",
            n,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let row = |i: usize| {
                    let (name, to) = this.rows.get(i)?.clone();
                    let used = matches!(&to, To::Use(id) if *id == on);
                    let mark = match to {
                        To::Edit => Some(if on.is_some() { IconName::Pencil } else { IconName::Plus }),
                        _ => used.then_some(IconName::Check),
                    };
                    let el = h_flex()
                        .id(("env-row", i))
                        .w_full()
                        .h(rems(ROW))
                        .px_2()
                        .gap_2()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .map(|d| {
                            if i == this.at {
                                d.bg(k.accent.opacity(0.18))
                            } else {
                                d.hover(|d| d.bg(k.raised))
                            }
                        })
                        .child(
                            div()
                                .w(rems(1.))
                                .flex_none()
                                .children(mark.map(|m| icon(m).xsmall().text_color(k.muted))),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(name))
                        .on_click(cx.listener(move |this, _, w, cx| this.pick(i, w, cx)))
                        .test_support();
                    // The last one is no environment, so a line sets it apart.
                    let last = matches!(this.rows[i].1, To::Edit);
                    Some(div().w_full().when(last, |d| d.border_t_1().border_color(k.border)).child(el))
                };
                range.filter_map(row).collect()
            }),
        );
        v_flex()
            .id("env-menu")
            .test_support()
            .occlude()
            .w(rems(20.))
            .p_1()
            .gap_1()
            .rounded(px(10.))
            .bg(k.surface)
            .border_1()
            .border_color(k.border)
            .shadow_md()
            .text_sm()
            .text_color(k.text)
            .on_mouse_down_out(cx.listener(|this, _, w, cx| this.close(w, cx)))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.step(-1, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.step(1, cx)))
            .capture_action(cx.listener(|this, _: &Enter, w, cx| {
                cx.stop_propagation();
                this.pick(this.at, w, cx)
            }))
            .capture_action(cx.listener(|this, _: &Escape, w, cx| {
                cx.stop_propagation();
                this.close(w, cx)
            }))
            .child(
                entry(&self.find)
                    .small()
                    .appearance(false)
                    .prefix(icon(IconName::Search).xsmall().text_color(k.muted)),
            )
            .child(div().h(px(1.)).bg(k.border))
            .when(n == 0, |d| {
                d.child(div().px_2().py_1().text_color(k.muted).child("No environment by that name"))
            })
            .child(list.track_scroll(&self.scroll).h(rems(ROW * n.min(10) as f32)))
    }
}
