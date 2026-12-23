//! The start screen: get to a first request, and pick a look on the way.

use crate::mood::{Mood, wordmark};
use crate::settings_view::{accent_picker, look_picker, mode_picker, window_picker};
use crate::state::state;
use crate::transfer;
use crate::ui::*;
use api_er_core::{Request, curl};

pub struct Wizard {
    paste: Entity<InputState>,
    /// Collections that were there before, to tell what an import added.
    had: usize,
    _subs: [Subscription; 2],
}

/// The start screen is done; the shell can take it down and open this request.
pub struct Finished(pub Option<Request>);
impl EventEmitter<Finished> for Wizard {}

impl Wizard {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let paste = input("", "Paste an address or a cURL command", window, cx);
        let _subs = [
            cx.observe(&state(cx), |_, _, cx| cx.notify()),
            cx.subscribe_in(&paste, window, |this, _, e: &InputEvent, w, cx| {
                if matches!(e, InputEvent::PressEnter { .. }) {
                    this.open(w, cx);
                }
            }),
        ];
        // Once it is on screen, so a paste goes straight into it.
        let focus = paste.focus_handle(cx);
        window.defer(cx, move |w, cx| focus.focus(w, cx));
        Self { paste, had: state(cx).read(cx).collections.len(), _subs }
    }

    fn finish(&mut self, open: Option<Request>, cx: &mut Context<Self>) {
        crate::settings_view::edit(cx, |s| s.onboarded = true);
        cx.emit(Finished(open));
    }

    /// Turn what was pasted into a request.
    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match curl::from_text(&self.paste.read(cx).value()) {
            Ok(r) => self.finish(Some(r), cx),
            Err(e) => toast_err(format!("{e:#}"), window, cx),
        }
    }

    fn start(&self, cx: &mut Context<Self>) -> Div {
        let k = skin(cx);
        let way = |id: &'static str, i: IconName, name: &'static str, line: &'static str| {
            h_flex()
                .id(id)
                .w_full()
                .gap_3()
                .p_2()
                .rounded(px(10.))
                .cursor_pointer()
                .hover(|d| d.bg(k.raised))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(rems(2.5))
                        .rounded(px(9.))
                        .bg(k.accent.opacity(0.16))
                        .child(icon(i).size(rems(1.2)).text_color(k.accent)),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_weight(FontWeight::MEDIUM).child(name))
                        .child(div().text_sm().text_color(k.muted).child(line)),
                )
                .child(icon(IconName::ChevronRight).small().text_color(k.muted))
        };
        let new = state(cx).read(cx).collections.len().saturating_sub(self.had);
        card("Start with a request", cx)
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.paste)))
                    .child(
                        Button::new("open")
                            .primary()
                            .label("Open")
                            .on_click(cx.listener(|this, _, w, cx| this.open(w, cx))),
                    ),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap_1()
                    .child(
                        way(
                            "import",
                            IconName::Download,
                            "Import from Postman",
                            "Pick files or a zip, or drop them here",
                        )
                        .on_click(|_, w, cx| transfer::import(w, cx)),
                    )
                    .child(
                        way(
                            "samples",
                            IconName::Sparkles,
                            "Try a sample",
                            "Opens a friendly request, ready to send",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            let first = transfer::add_samples(cx);
                            this.finish(first, cx)
                        })),
                    )
                    .child(
                        way("blank", IconName::Plus, "Empty request", "Start from nothing").on_click(
                            cx.listener(|this, _, _, cx| this.finish(Some(Request::default()), cx)),
                        ),
                    ),
            )
            .when(new > 0, |d| {
                d.child(
                    h_flex()
                        .gap_2()
                        .px_2()
                        .text_sm()
                        .text_color(k.good)
                        .child(icon(IconName::CircleCheck).small())
                        .child(if new == 1 {
                            "1 collection is in".to_owned()
                        } else {
                            format!("{new} collections are in")
                        }),
                )
            })
    }

    fn looks(&self, cx: &App) -> Div {
        let k = skin(cx);
        let row = |name: &'static str, el: Div| {
            h_flex()
                .gap_3()
                .child(div().w(rems(4.5)).flex_none().text_sm().text_color(k.muted).child(name))
                .child(div().flex_1().min_w_0().child(h_flex().child(el)))
        };
        card("Make it yours", cx)
            .child(row("Theme", look_picker(cx)))
            .child(row("Accent", accent_picker(cx)))
            .child(row("Window", window_picker(cx)))
            .child(mode_picker(cx))
    }
}

fn card(title: &'static str, cx: &App) -> Div {
    let k = skin(cx);
    v_flex()
        .flex_1()
        .min_w_0()
        .p_5()
        .gap_4()
        .rounded(px(14.))
        .bg(k.surface)
        .border_1()
        .border_color(k.border.opacity(0.6))
        .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(title))
}

impl Render for Wizard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let ready = state(cx).read(cx).collections.len() > self.had;
        let wide = window.viewport_size().width > rems(56.).to_pixels(window.rem_size());
        let done = Button::new("done").on_click(cx.listener(|this, _, _, cx| this.finish(None, cx)));
        let cards = if wide { h_flex().items_stretch() } else { v_flex() };
        let page = v_flex()
            .w_full()
            .gap_6()
            .child(v_flex().items_center().child(wordmark(3.2, Mood::Happy, "start", cx)))
            .child(cards.w_full().gap_4().child(self.start(cx)).child(self.looks(cx)))
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .text_color(k.muted)
                            .child("You can change the look in Settings any time."),
                    )
                    .child(if ready { done.primary().label("Start") } else { done.ghost().label("Skip") }),
            );
        div()
            .id("start")
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .overflow_y_scroll()
            .on_drop(|f: &ExternalPaths, w, cx| transfer::import_files(f.paths().to_vec(), w, cx))
            // Auto margins centre it, yet keep the top in reach when the window is short.
            .child(div().w_full().max_w(rems(62.)).flex_none().my_auto().p_6().child(reveal(
                "start-page",
                page,
                cx,
            )))
    }
}
