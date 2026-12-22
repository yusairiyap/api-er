//! First run: pick a look, a mode, bring your things.

use crate::mood::{Mood, wordmark};
use crate::settings_view::{accent_picker, look_picker, mode_picker};
use crate::state::state;
use crate::transfer;
use crate::ui::*;

pub struct Wizard {
    step: usize,
    had: usize,
}

/// The wizard is finished; the shell can take it down.
pub struct Finished;
impl EventEmitter<Finished> for Wizard {}

impl Wizard {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.observe(&state(cx), |_, _, cx| cx.notify()).detach();
        Self { step: 0, had: state(cx).read(cx).collections.len() }
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        crate::settings_view::edit(cx, |s| s.onboarded = true);
        cx.emit(Finished);
    }
}

impl Render for Wizard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let st = state(cx);
        let have = st.read(cx).collections.len();
        let (title, body) = match self.step {
            0 => (
                "Make it yours",
                v_flex()
                    .gap_5()
                    .items_center()
                    .child(look_picker(cx))
                    .child(accent_picker(cx)),
            ),
            1 => ("How much do you want to see?", v_flex().w_full().child(mode_picker(cx))),
            _ => {
                let card = |id: &'static str, i: IconName, name: &'static str, line: &'static str| {
                    v_flex()
                        .id(id)
                        .flex_1()
                        .items_center()
                        .gap_2()
                        .p_5()
                        .rounded(px(12.))
                        .border_2()
                        .border_color(k.border)
                        .cursor_pointer()
                        .hover(|d| d.border_color(k.accent).bg(k.raised))
                        .child(icon(i).size(rems(2.)).text_color(k.accent))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
                        .child(div().text_sm().text_center().text_color(k.muted).child(line))
                };
                (
                    "Bring your requests",
                    v_flex()
                        .w_full()
                        .gap_4()
                        .child(
                            h_flex()
                                .gap_3()
                                .items_stretch()
                                .child(
                                    card(
                                        "import",
                                        IconName::Download,
                                        "Import from Postman",
                                        "Collections, environments, or a zip of both",
                                    )
                                    .on_click(|_, w, cx| transfer::import(w, cx)),
                                )
                                .child(
                                    card(
                                        "samples",
                                        IconName::Sparkles,
                                        "Try the samples",
                                        "A few friendly requests to play with",
                                    )
                                    .on_click(|_, _, cx| transfer::add_samples(cx)),
                                ),
                        )
                        .when(have > self.had, |d| {
                            let n = have - self.had;
                            d.child(
                                h_flex()
                                    .justify_center()
                                    .gap_2()
                                    .text_sm()
                                    .text_color(k.good)
                                    .child(icon(IconName::CircleCheck).small())
                                    .child(if n == 1 {
                                        "1 collection is in".to_owned()
                                    } else {
                                        format!("{n} collections are in")
                                    }),
                            )
                        }),
                )
            }
        };
        let last = self.step == 2;
        let happy = if last { Mood::Happy } else { Mood::Idle };
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(k.bg)
            .on_drop(|f: &ExternalPaths, w, cx| transfer::import_files(f.paths().to_vec(), w, cx))
            .child(
                v_flex()
                    .w(rems(42.))
                    .items_center()
                    .gap_8()
                    .child(wordmark(3.4, happy, format!("wizard-{last}"), cx))
                    .child(
                        v_flex()
                            .w_full()
                            .min_h(rems(15.))
                            .items_center()
                            .gap_6()
                            .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(title))
                            .child(reveal(("step", self.step), body.w_full(), cx)),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .child(
                                Button::new("back")
                                    .ghost()
                                    .label(if self.step == 0 { "Skip" } else { "Back" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.step == 0 {
                                            return this.finish(cx);
                                        }
                                        this.step -= 1;
                                        cx.notify();
                                    })),
                            )
                            .child(h_flex().gap_2().children((0..3).map(|i| {
                                div()
                                    .h(px(6.))
                                    .w(px(if i == self.step { 22. } else { 6. }))
                                    .rounded_full()
                                    .bg(if i == self.step { k.accent } else { k.border })
                            })))
                            .child(
                                Button::new("next")
                                    .primary()
                                    .label(if last { "Start" } else { "Next" })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if last {
                                            return this.finish(cx);
                                        }
                                        this.step += 1;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }
}
