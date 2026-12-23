//! Shared imports and small building blocks.

pub use crate::theme::{CODE_FONT, skin};
pub use gpui_kit::assets::IconName;
pub use gpui_kit::component::button::{Button, ButtonVariants as _};
pub use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
pub use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
pub use gpui_kit::component::scroll::ScrollableElement as _;
pub use gpui_kit::component::{
    Disableable as _, Icon, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
pub use gpui_kit::prelude::*;
pub use gpui_kit::*;
pub use std::rc::Rc;
pub use std::time::Duration;

use std::sync::LazyLock;

/// Network and scripts run here; the UI thread only awaits results.
pub static RT: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio runtime")
});

pub fn icon(i: IconName) -> Icon {
    Icon::new(i)
}

/// Icon-only button with a tooltip.
pub fn tool(id: impl Into<ElementId>, i: IconName, tip: impl Into<SharedString>) -> Button {
    Button::new(id).icon(icon(i)).ghost().small().tooltip(tip)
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
            div()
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
                .on_click(move |_, w, cx| on(v.clone(), w, cx))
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

/// Content that eases in when `key` changes.
pub fn reveal(key: impl Into<ElementId>, el: Div, cx: &App) -> AnyElement {
    if !crate::state::state(cx).read(cx).settings.animations {
        return el.into_any_element();
    }
    el.with_animation(
        key,
        Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()),
        |d, t| d.opacity(0.25 + 0.75 * t).mt(px(6. * (1. - t))),
    )
    .into_any_element()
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
        if matches!(event, InputEvent::Blur) {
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
            .child(Input::new(&field))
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
