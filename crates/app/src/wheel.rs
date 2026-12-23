//! How far a notch of the mouse wheel goes. GPUI moves by the lines Windows asks for, which is
//! less than people are used to from a browser.

use crate::state::settings;
use crate::ui::*;
use std::cell::Cell;

#[derive(Default)]
struct Wheel {
    /// An event of ours is passing, it is long enough.
    passing: Rc<Cell<bool>>,
}

impl Global for Wheel {}

pub fn init(cx: &mut App) {
    cx.set_global(Wheel::default());
}

/// Draw this before anything that scrolls: every turn of the wheel goes further from here on.
pub fn watch(cx: &App) -> impl IntoElement + use<> {
    let passing = cx.global::<Wheel>().passing.clone();
    canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                let by = settings(cx).wheel;
                let ScrollDelta::Lines(l) = e.delta else { return };
                // With Ctrl it zooms, which has its own steps.
                if phase != DispatchPhase::Capture || passing.get() || e.modifiers.control || by == 1. {
                    return;
                }
                cx.stop_propagation();
                let e = ScrollEvent { delta: ScrollDelta::Lines(point(l.x * by, l.y * by)), ..e.clone() };
                let passing = passing.clone();
                // Not at once: the window is still busy with this one.
                window.defer(cx, move |window, cx| {
                    passing.set(true);
                    window.dispatch_event(gpui_kit::InputEvent::to_platform_input(e), cx);
                    passing.set(false);
                });
            });
        },
    )
    .absolute()
}
