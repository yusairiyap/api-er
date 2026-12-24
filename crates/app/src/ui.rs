//! Shared imports and small building blocks.

pub use crate::float::{ContextMenuExt as _, DropdownMenu as _, Spot, Tip as _};
pub use crate::theme::{CODE_FONT, skin};
pub use gpui_kit::assets::IconName;
use gpui_kit::base::{ResizeHandleRenderer, ResizeHandleState};
pub use gpui_kit::component::button::{Button, ButtonVariants as _};
pub use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
pub use gpui_kit::component::menu::PopupMenuItem;
pub use gpui_kit::component::scroll::ScrollableElement as _;
pub use gpui_kit::component::{
    Disableable as _, Icon, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
pub use gpui_kit::component::{ResizablePanel, ResizablePanelGroup, ResizableState, resizable_panel};
pub use gpui_kit::prelude::*;
pub use gpui_kit::*;
pub use std::rc::Rc;
pub use std::time::Duration;

use std::sync::LazyLock;

/// Network and scripts run here; the UI thread only awaits results.
pub static RT: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    // One per core would be dozens on a large computer, and waiting for answers is not much work.
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(cores.clamp(2, 8))
        .enable_all()
        .build()
        .expect("tokio runtime")
});

pub fn icon(i: IconName) -> Icon {
    Icon::new(i)
}

/// Icon-only button with a tooltip.
pub fn tool(id: impl Into<ElementId>, i: IconName, tip: impl Into<SharedString>) -> Button {
    let tip = tip.into();
    Button::new(id).icon(icon(i)).ghost().small().accessibility_label(tip.clone()).tip(tip)
}

/// A drawn single-line field, with our own menu on a right click.
pub fn entry(e: &Entity<InputState>) -> Input {
    Input::new(e).context_menu(crate::float::edit_menu(e))
}

/// The same for text of many lines.
pub fn area(e: &Entity<EditorState>) -> Editor {
    Editor::new(e).context_menu(crate::float::edit_menu(e))
}

/// GET, POST, TCP… in the method's colour.
pub fn badge(method: &str, cx: &App) -> Div {
    let short = match method {
        "DELETE" => "DEL",
        "OPTIONS" => "OPT",
        m => m,
    };
    div()
        .flex_none()
        .w(rems(2.3))
        .text_size(rems(0.66))
        .font_weight(FontWeight::BOLD)
        .text_color(skin(cx).method(method))
        .child(short.to_owned())
}

/// Pick one of a few options.
pub fn segmented<T: Clone + PartialEq + 'static>(
    id: &'static str,
    options: impl IntoIterator<Item = (T, SharedString)>,
    current: T,
    cx: &App,
    on: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Div {
    let k = skin(cx);
    let on = Rc::new(on);
    h_flex().flex_none().p_0p5().gap_0p5().rounded(px(9.)).bg(k.raised).children(
        options.into_iter().enumerate().map(move |(i, (v, label))| {
            let (on, active) = (on.clone(), v == current);
            let el = div()
                .id((id, i))
                .px_2p5()
                .py_1()
                .rounded(px(7.))
                .text_sm()
                .cursor_pointer()
                .map(|d| {
                    if active {
                        d.bg(k.surface).text_color(k.text).font_weight(FontWeight::MEDIUM)
                    } else {
                        d.text_color(k.muted).hover(|d| d.text_color(k.text))
                    }
                })
                .child(label)
                .on_click(move |_, w, cx| on(v.clone(), w, cx));
            if !active {
                return el.test_support().into_any_element();
            }
            let key = SharedString::from(format!("on-{id}-{i}"));
            animate(key, 200, el, cx, move |d, t| d.bg(k.surface.opacity(t)))
        }),
    )
}

pub fn ms(v: f64) -> String {
    match v {
        v if v >= 10_000.0 => format!("{:.1} s", v / 1000.0),
        v if v >= 1000.0 => format!("{:.2} s", v / 1000.0),
        v if v >= 100.0 => format!("{v:.0} ms"),
        v => format!("{v:.1} ms"),
    }
}

pub fn bytes(n: usize) -> String {
    match n {
        n if n >= 1 << 20 => format!("{:.1} MB", n as f64 / 1048576.0),
        n if n >= 1024 => format!("{:.1} KB", n as f64 / 1024.0),
        n => format!("{n} B"),
    }
}

pub fn copy(text: impl Into<String>, what: &str, window: &mut Window, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
    toast_ok(format!("{what} copied"), window, cx);
}

pub fn toast_ok(m: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    window.push_notification(gpui_kit::component::notification::Notification::success(m), cx);
}

pub fn toast_info(m: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    window.push_notification(gpui_kit::component::notification::Notification::info(m), cx);
}

pub fn toast_err(m: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    window.push_notification(gpui_kit::component::notification::Notification::error(m), cx);
}

/// Centered hint for an empty area: a picture, one line, and usually an action.
pub fn empty(i: IconName, line: impl Into<SharedString>, cx: &App) -> Div {
    let k = skin(cx);
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_3()
        .text_color(k.muted)
        .child(icon(i).size(rems(2.2)).text_color(k.muted.opacity(0.6)))
        .child(div().text_sm().text_center().px_4().child(line.into()))
}

/// Plays once when `key` is first drawn: `f` gets the element and 0 to 1, easing out. Without
/// animations it is the plain element, so `f` at 1 must change nothing.
pub fn animate<E: IntoElement + 'static>(
    key: impl Into<ElementId>,
    millis: u64,
    el: E,
    cx: &App,
    f: impl Fn(E, f32) -> E + 'static,
) -> AnyElement {
    if !crate::state::settings(cx).animations {
        return el.into_any_element();
    }
    let a = Animation::new(Duration::from_millis(millis)).with_easing(ease_out_quint());
    el.with_animation(key, a, f).into_any_element()
}

/// The round corners inside a pane, within its border.
pub const CORNER: Pixels = px(11.);

/// Between cards the gap is the divider: only a short bar while the pointer is on it. A line
/// would run past the round corners.
pub fn grip() -> ResizeHandleRenderer {
    Rc::new(|handle, _, cx| {
        let k = skin(cx);
        let (long, color) = match handle.state() {
            ResizeHandleState::Idle => return Some(div().into_any_element()),
            ResizeHandleState::Hovered => (28., k.muted.opacity(0.5)),
            _ => (44., k.accent),
        };
        let bar = div().flex_none().rounded_full().bg(color);
        let line = div().flex_none().flex();
        Some(
            match handle.axis() {
                Axis::Horizontal => {
                    line.w(px(1.)).h_full().items_center().child(bar.w(px(3.)).h(px(long)).ml(px(-1.)))
                }
                Axis::Vertical => {
                    line.h(px(1.)).w_full().justify_center().child(bar.h(px(3.)).w(px(long)).mt(px(-1.)))
                }
            }
            .into_any_element(),
        )
    })
}

/// A part of a split that starts at `share` of it, or as large as the others.
pub fn part(share: Option<f32>) -> ResizablePanel {
    let p = resizable_panel();
    // The panel takes this until it is first measured, and its own size from then on.
    share.map_or(p, |s| resizable_panel().flex_basis(relative(s)))
}

/// What each part of a split takes of it.
pub fn shares(split: &Entity<ResizableState>, cx: &App) -> Vec<f32> {
    let sizes: Vec<f32> = split.read(cx).sizes().iter().map(|s| s.as_f32()).collect();
    let all = sizes.iter().sum::<f32>().max(1.);
    sizes.iter().map(|s| s / all).collect()
}

/// Two parts, `v` or `h`, that keep the shares they were dragged to under `name`.
pub fn split(
    group: ResizablePanelGroup,
    name: &'static str,
    parts: impl FnOnce(ResizablePanel, ResizablePanel) -> [ResizablePanel; 2],
    cx: &App,
) -> ResizablePanelGroup {
    let kept = crate::state::settings(cx).panes.splits.get(name).filter(|s| s.len() == 2);
    let at = |i: usize| kept.map(|s| s[i]);
    group.children(parts(part(at(0)), part(at(1)))).on_resize(move |split, _, cx| {
        let now = shares(split, cx);
        crate::settings_view::edit(cx, |s| {
            s.panes.splits.insert(name.into(), now);
        })
    })
}

/// Content that rises into place when `key` changes.
pub fn reveal(key: impl Into<ElementId>, el: Div, cx: &App) -> AnyElement {
    slide(key, 0., 12., el, cx)
}

/// Fades in while moving from `x`, `y` pixels away. The layout around it stays still.
pub fn slide(key: impl Into<ElementId>, x: f32, y: f32, el: Div, cx: &App) -> AnyElement {
    animate(key, 260, el.relative(), cx, move |d, t| {
        d.opacity(t).left(px(x * (1. - t))).top(px(y * (1. - t)))
    })
}

/// A card that opens over the rest, such as a list of suggestions.
pub fn pop<E: IntoElement + Styled + 'static>(key: impl Into<ElementId>, el: E, cx: &App) -> AnyElement {
    animate(key, 150, el, cx, |d, t| d.opacity(t).mt(px(-6. * (1. - t))))
}

/// How long what closes takes to go.
pub const LEAVE: Duration = Duration::from_millis(120);

/// The way back of [`pop`]. Whoever draws it drops the card after [`LEAVE`].
pub fn unpop<E: IntoElement + Styled + 'static>(key: impl Into<ElementId>, el: E, cx: &App) -> AnyElement {
    animate(key, LEAVE.as_millis() as u64, el, cx, |d, t| d.opacity(1. - t).mt(px(-4. * t)))
}

/// The `i`th of several that follow each other, out of the time of all.
pub fn stagger(t: f32, i: usize) -> f32 {
    let late = 0.06 * i.min(8) as f32;
    ((t - late) / (1. - late)).clamp(0., 1.)
}

/// A single-line field. Text that does not fit shows its end, where the differences are.
pub fn input(value: &str, placeholder: &str, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    let (v, p) = (value.to_owned(), placeholder.to_owned());
    let e = cx.new(|cx| InputState::new(window, cx).placeholder(p).default_value(v));
    show_end(&e, cx);
    let mut seen = e.read(cx).text().clone();
    window
        .observe(&e, cx, move |e, window, cx| {
            let now = e.read(cx).text();
            if *now == seen {
                return;
            }
            seen = now.clone();
            // Whoever is typing decides what is in view.
            if !e.focus_handle(cx).is_focused(window) {
                show_end(&e, cx);
            }
        })
        .detach();
    let left = |e: Entity<InputState>, event: &InputEvent, _: &mut Window, cx: &mut App| {
        if matches!(event, InputEvent::Blur) && !crate::float::holds(&e.focus_handle(cx), cx) {
            show_end(&e, cx);
        }
    };
    window.subscribe(&e, cx, left).detach();
    e
}

/// Caret and view to the end. The field stops where its text does.
pub fn show_end(e: &Entity<InputState>, cx: &mut App) {
    e.update(cx, |i, cx| {
        let end = i.text().len();
        if i.selected_range().is_empty() {
            i.set_selected_range(end..end, cx);
        }
        i.set_scroll_offset(point(px(-1e6), px(0.)), cx);
    });
}

pub fn editor(value: &str, lang: &str, window: &mut Window, cx: &mut App) -> Entity<EditorState> {
    let (v, l) = (value.to_owned(), lang.to_owned());
    let wrap = crate::state::state(cx).read(cx).settings.wrap_lines;
    cx.new(|cx| EditorState::new(window, cx).language(l).soft_wrap(wrap).default_value(v))
}

/// Confirm something that cannot be undone from inside the app.
pub fn confirm(
    title: String,
    detail: &'static str,
    action: &'static str,
    window: &mut Window,
    cx: &mut App,
    on: impl Fn(&mut Window, &mut App) + 'static,
) {
    let on = Rc::new(on);
    window.open_alert_dialog(cx, move |d, _, _| {
        let on = on.clone();
        d.title(title.clone())
            .description(detail)
            .show_cancel(true)
            .ok_text(action)
            .ok_variant(gpui_kit::component::button::ButtonVariant::Danger)
            .on_ok(move |_, w, cx| {
                on(w, cx);
                true
            })
    });
}

/// Ask for one line of text.
pub fn ask(
    title: &'static str,
    value: &str,
    action: &'static str,
    window: &mut Window,
    cx: &mut App,
    on: impl Fn(String, &mut Window, &mut App) + 'static,
) {
    ask_for(title, value, "Name", action, window, cx, on);
}

/// The same, with a hint of its own in the empty field.
pub fn ask_for(
    title: &'static str,
    value: &str,
    hint: &'static str,
    action: &'static str,
    window: &mut Window,
    cx: &mut App,
    on: impl Fn(String, &mut Window, &mut App) + 'static,
) {
    let field = input(value, hint, window, cx);
    field.update(cx, |f, cx| f.select_all(window, cx));
    let on = Rc::new(on);
    let first = std::cell::Cell::new(true);
    window.open_dialog(cx, move |d, w, cx| {
        if first.replace(false) {
            field.focus_handle(cx).focus(w, cx);
        }
        let (on, f) = (on.clone(), field.clone());
        d.title(title)
            .w(px(420.))
            .child(entry(&field))
            .button_props(
                gpui_kit::component::dialog::DialogButtonProps::default().ok_text(action).show_cancel(true),
            )
            .footer(
                gpui_kit::component::dialog::DialogFooter::new().child(
                    gpui_kit::component::dialog::DialogAction::new()
                        .child(Button::new("ok").primary().label(action)),
                ),
            )
            .on_ok(move |_, w, cx| {
                let v = f.read(cx).value().trim().to_owned();
                if v.is_empty() {
                    return false;
                }
                on(v, w, cx);
                true
            })
    });
}
