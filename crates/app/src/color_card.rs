//! The colours of a filter chip: a grid of ready ones, and a card to mix any other.

use crate::ui::*;
use gpui_kit::component::color_picker::{ColorPickerEvent, ColorPickerState};
use gpui_kit::component::input::{Enter, Escape};
use gpui_kit::component::slider::Slider;

/// Ready colours besides the chart ones.
pub const MORE: [(u32, &str); 6] = [
    (0xe5484d, "Red"),
    (0x12a5a5, "Teal"),
    (0x2f9fd0, "Sky"),
    (0x6e9f18, "Lime"),
    (0xa9744f, "Brown"),
    (0x8b8d98, "Grey"),
];

/// One round colour, ringed when it is the one in use.
pub fn swatch(id: impl Into<ElementId>, color: Hsla, on: bool, name: &str, cx: &App) -> Stateful<Div> {
    let k = skin(cx);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(rems(1.6))
        .rounded_full()
        .border_2()
        .border_color(if on { k.text } else { k.text.opacity(0.) })
        .cursor_pointer()
        .hover(|d| d.border_color(k.muted))
        .child(div().size(rems(1.05)).rounded_full().bg(color))
        .tip(name.to_owned())
}

pub fn to_rgb(c: Hsla) -> u32 {
    let c = c.to_rgb();
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u32;
    byte(c.r) << 16 | byte(c.g) << 8 | byte(c.b)
}

type Picked = Rc<dyn Fn(u32, &mut App)>;

pub struct ColorCard {
    picker: Entity<ColorPickerState>,
    on: Picked,
    focus: FocusHandle,
    _sub: Subscription,
}

impl EventEmitter<DismissEvent> for ColorCard {}

/// Every change shows at once, so what it looks like is seen where it will be.
pub fn open(spot: Spot, now: Hsla, on: impl Fn(u32, &mut App) + 'static, window: &mut Window, cx: &mut App) {
    let on: Picked = Rc::new(on);
    let card = cx.new(|cx| {
        let picker = cx.new(|cx| ColorPickerState::new(window, cx).default_value(now));
        let _sub = cx.subscribe(&picker, |this: &mut ColorCard, _, e: &ColorPickerEvent, cx| {
            let ColorPickerEvent::Change(c) = e;
            if let Some(c) = c {
                (this.on)(to_rgb(*c), cx);
                cx.notify();
            }
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        ColorCard { picker, on, focus, _sub }
    });
    crate::float::show(card, spot, None, cx);
}

impl ColorCard {
    /// A slider over the colours it moves through.
    fn track(&self, name: &'static str, slider: Slider, color: impl Fn(f32) -> Hsla, cx: &App) -> Div {
        const STEPS: usize = 36;
        let k = skin(cx);
        h_flex()
            .gap_2()
            .child(div().w(rems(4.5)).flex_none().text_xs().text_color(k.muted).child(name))
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .flex_1()
                    .h(rems(1.6))
                    .child(
                        h_flex()
                            .absolute()
                            .left_0()
                            .right_0()
                            .h(rems(0.55))
                            .rounded_full()
                            .overflow_hidden()
                            .children(
                                (0..STEPS).map(|i| {
                                    div().flex_1().h_full().bg(color(i as f32 / (STEPS - 1) as f32))
                                }),
                            ),
                    )
                    .child(slider.flex_1().bg(gpui_kit::transparent_black())),
            )
    }
}

impl Render for ColorCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.picker.update(cx, |p, cx| p.sync_pending_value(window, cx));
        let k = skin(cx);
        let p = self.picker.read(cx);
        let now = p.displayed_color().unwrap_or(k.accent);
        let (sliders, hex) = (p.sliders().clone(), p.hex_input().clone());
        v_flex()
            .id("color-card")
            .test_support()
            .track_focus(&self.focus)
            .occlude()
            .w(rems(19.))
            .p_3()
            .gap_2()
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
            .capture_action(cx.listener(|_, _: &Enter, _, cx| {
                cx.stop_propagation();
                cx.emit(DismissEvent)
            }))
            .child(self.track("Hue", Slider::new(sliders.hue()), |v| hsla(v, 0.85, 0.55, 1.), cx))
            .child(self.track(
                "Saturation",
                Slider::new(sliders.saturation()),
                |v| hsla(now.h, v, now.l, 1.),
                cx,
            ))
            .child(self.track(
                "Lightness",
                Slider::new(sliders.lightness()),
                |v| hsla(now.h, now.s, v, 1.),
                cx,
            ))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().size(rems(1.8)).flex_none().rounded(px(7.)).bg(now))
                    .child(div().flex_1().min_w_0().child(entry(&hex).small())),
            )
    }
}
