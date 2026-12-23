//! Larger and smaller text in editors, answers and logs: Ctrl with +, - or the wheel over one.
//! Everywhere else the same keys change the size of the whole window.

use crate::settings_view::edit;
use crate::shell::{ZoomIn, ZoomOut, ZoomReset};
use crate::ui::*;
use std::cell::Cell;

/// Sizes of code text, in pixels.
pub const LEAST: f32 = 8.;
pub const MOST: f32 = 32.;
const USUAL: f32 = 13.;

#[derive(Default)]
struct Zoom {
    /// The pointer is over text that can be zoomed. Set while drawing, so it notifies nobody.
    over: Rc<Cell<bool>>,
    /// What is left of a wheel that turns in small steps.
    rest: f32,
}

impl Global for Zoom {}

/// For places the shell does not reach, like dialogs.
pub fn init(cx: &mut App) {
    cx.set_global(Zoom::default());
    cx.on_action(|_: &ZoomIn, cx| if_over(1., cx));
    cx.on_action(|_: &ZoomOut, cx| if_over(-1., cx));
    cx.on_action(|_: &ZoomReset, cx| if_over(0., cx));
}

pub fn over(cx: &App) -> bool {
    cx.global::<Zoom>().over.get()
}

fn if_over(by: f32, cx: &mut App) {
    if over(cx) {
        text(by, cx)
    }
}

/// Change the size of code by some pixels, 0 for the usual one.
pub fn text(by: f32, cx: &mut App) {
    edit(cx, |s| s.code_size = if by == 0. { USUAL } else { (s.code_size + by).clamp(LEAST, MOST) });
}

/// Draw this before anything that can be zoomed: it forgets where the pointer was.
pub fn watch(cx: &App) -> impl IntoElement + use<> {
    let over = cx.global::<Zoom>().over.clone();
    canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            over.set(false);
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, _, _| {
                if phase == DispatchPhase::Capture {
                    over.set(false)
                }
            });
        },
    )
    .absolute()
}

/// Let the text in `d` be zoomed. Its children come first, so they cannot cover this.
pub fn zooms<E: ParentElement + Styled + InteractiveElement>(d: E, cx: &App) -> E {
    let over = cx.global::<Zoom>().over.clone();
    // Being hovered does not count right after a key, but being where the wheel would go does.
    let area = canvas(
        |b, window, _| window.insert_hitbox(b, HitboxBehavior::Normal),
        move |_, here, window, _| {
            if here.should_handle_scroll(window) {
                over.set(true)
            }
            let spot = here.clone();
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, _| {
                if phase == DispatchPhase::Capture && spot.should_handle_scroll(window) {
                    over.set(true)
                }
            });
            window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture
                    || !e.modifiers.control
                    || !here.should_handle_scroll(window)
                {
                    return;
                }
                cx.stop_propagation();
                let turned = match e.delta {
                    ScrollDelta::Lines(l) => l.y.clamp(-1., 1.),
                    ScrollDelta::Pixels(p) => f32::from(p.y) / 40.,
                };
                let z = cx.global_mut::<Zoom>();
                z.rest += turned;
                let by = (z.rest * 2.).trunc() / 2.;
                z.rest -= by;
                if by != 0. {
                    text(by, cx);
                }
            });
        },
    );
    d.relative()
        .on_action(|_: &ZoomIn, _, cx| text(1., cx))
        .on_action(|_: &ZoomOut, _, cx| text(-1., cx))
        .on_action(|_: &ZoomReset, _, cx| text(0., cx))
        .child(area.absolute().inset_0())
}
