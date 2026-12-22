//! Everything that went over the wire since the app started, with full logs.

use crate::state::{settings, state};
use crate::ui::*;
use api_er_core::{Exchange, transcript};
use gpui_kit::component::{h_resizable, resizable_panel};

pub struct Console {
    picked: Option<Rc<Exchange>>,
    log: Entity<EditorState>,
    _sub: Subscription,
}

impl Console {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let log = editor("", "text", window, cx);
        let _sub = cx.observe(&state(cx), |_, _, cx| cx.notify());
        Self { picked: None, log, _sub }
    }

    fn text(x: &Exchange, cx: &App) -> String {
        transcript::full(x, settings(cx).redact_logs)
    }

    fn pick(&mut self, x: Rc<Exchange>, window: &mut Window, cx: &mut Context<Self>) {
        let text = Self::text(&x, cx);
        self.log.update(cx, |l, cx| l.set_value(text, window, cx));
        self.picked = Some(x);
        cx.notify();
    }
}

impl Render for Console {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let items = Rc::new(state(cx).read(cx).console.clone());
        let n = items.len();
        let all = items.clone();
        let head = h_flex()
            .gap_2()
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Console"))
            .child(div().flex_1())
            .when(n > 0, |d| {
                d.child(tool("copy-all", IconName::Copy, "Copy every log").on_click(move |_, w, cx| {
                    let t: Vec<_> = all.iter().map(|x| Self::text(x, cx)).collect();
                    copy(t.join("\n\n"), "Every log", w, cx)
                }))
                .child(tool("clear", IconName::Trash, "Clear").on_click(cx.listener(
                    |this, _, w, cx| {
                        this.picked = None;
                        this.log.update(cx, |l, cx| l.set_value("", w, cx));
                        state(cx).update(cx, |s, cx| {
                            s.console.clear();
                            cx.notify();
                        })
                    },
                )))
            });
        let body = if n == 0 {
            empty(IconName::SquareTerminal, "Every request and its answer is logged here", cx)
                .into_any_element()
        } else {
            let picked = self.picked.as_ref().map(|x| x.id.clone());
            let list = uniform_list(
                "sent",
                n,
                cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                    let k = skin(cx);
                    range
                        .filter_map(|i| {
                            // Newest first.
                            let x = items.get(n - 1 - i)?.clone();
                            let on = picked.as_ref() == Some(&x.id);
                            let (x1, x2) = (x.clone(), x.clone());
                            let group = SharedString::from(format!("sent-{i}"));
                            Some(
                                h_flex()
                                    .id(i)
                                    .group(group.clone())
                                    .w_full()
                                    .h(rems(2.))
                                    .gap_2()
                                    .px_2()
                                    .rounded(px(7.))
                                    .text_sm()
                                    .cursor_pointer()
                                    .map(|d| {
                                        if on {
                                            d.bg(k.accent.opacity(0.16))
                                        } else {
                                            d.hover(|d| d.bg(k.raised))
                                        }
                                    })
                                    .child(div().flex_none().size(rems(0.45)).rounded_full().bg(if x.ok() {
                                        k.good
                                    } else {
                                        k.bad
                                    }))
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_xs()
                                            .text_color(k.muted)
                                            .child(x.at.format("%H:%M:%S").to_string()),
                                    )
                                    .child(badge(&x.sent.method, cx))
                                    .child(div().flex_1().min_w_0().truncate().child(x.sent.url.clone()))
                                    .when(x.status() > 0, |d| {
                                        d.child(
                                            div()
                                                .text_color(k.status(x.status()))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(x.status().to_string()),
                                        )
                                    })
                                    .child(div().flex_none().text_color(k.muted).child(ms(x.timing.total_ms)))
                                    .child(
                                        div().invisible().group_hover(group, |d| d.visible()).child(
                                            Button::new(("copy", i))
                                                .ghost()
                                                .xsmall()
                                                .icon(icon(IconName::Copy))
                                                .tooltip("Copy full log")
                                                .on_click(move |_, w, cx| {
                                                    cx.stop_propagation();
                                                    copy(Self::text(&x1, cx), "Full log", w, cx)
                                                }),
                                        ),
                                    )
                                    .on_click(
                                        cx.listener(move |this, _, w, cx| this.pick(x2.clone(), w, cx)),
                                    ),
                            )
                        })
                        .collect()
                }),
            )
            .size_full();
            let detail = match &self.picked {
                None => {
                    empty(IconName::ScrollText, "Pick a line to read its full log", cx).into_any_element()
                }
                Some(x) => {
                    let x = x.clone();
                    div()
                        .relative()
                        .size_full()
                        .child(Editor::new(&self.log).readonly(true).bordered(false).h(relative(1.)))
                        .child(
                            div().absolute().top_1().right_3().child(
                                Button::new("copy-log")
                                    .small()
                                    .icon(icon(IconName::Copy))
                                    .label("Copy")
                                    .on_click(move |_, w, cx| copy(Self::text(&x, cx), "Full log", w, cx)),
                            ),
                        )
                        .into_any_element()
                }
            };
            h_resizable("console")
                .child(resizable_panel().child(div().size_full().pr_1().child(list)))
                .child(resizable_panel().child(div().size_full().pl_1().child(detail)))
                .into_any_element()
        };
        v_flex()
            .size_full()
            .p_2()
            .gap_1()
            .rounded(px(12.))
            .bg(k.surface)
            .child(head.px_1())
            .child(div().flex_1().min_h_0().child(body))
    }
}
