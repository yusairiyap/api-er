//! Text that does not fit its field: it fades out where it is cut, and glides to what the
//! pointer is at, so all of it can be read without a click.

use crate::state::settings;
use crate::ui::*;
use gpui_kit::component::input::TextDecoration;
use std::collections::HashMap;
use std::ops::Range;
use std::time::Instant;

/// How wide the fade is.
const FADE: f32 = 26.;
/// Share of the way made in a second is `1 - e^-SPEED`.
const SPEED: f32 = 7.;

struct Glide {
    /// Where it rested, which is the end: the field leaves some room for the caret there.
    end: Pixels,
    /// 0 shows the start, 1 the end.
    to: f32,
    at: Instant,
    was: Pixels,
    /// Frames without getting closer: the field goes no further.
    stuck: u8,
    /// The pointer is gone: done once it is there.
    last: bool,
}

#[derive(Default)]
struct Glides(HashMap<EntityId, Glide>);

impl Global for Glides {}

pub fn init(cx: &mut App) {
    cx.set_global(Glides::default());
}

/// The part in view, and where the whole text starts and ends.
fn extent(i: &InputState) -> Option<(Bounds<Pixels>, Pixels, Pixels)> {
    let len = i.text().len();
    if len == 0 || i.presentation().is_masked() {
        return None;
    }
    let (start, end) = (i.range_to_bounds(&(0..0))?.left(), i.range_to_bounds(&(len..len))?.right());
    Some((i.input_bounds(), start, end))
}

/// How visible each letter near a cut end is.
fn fades(i: &InputState) -> Vec<(Range<usize>, f32)> {
    let Some((view, start, end)) = extent(i) else { return vec![] };
    let value = i.value();
    let near = |x: Pixels| {
        let at = i.index_for_mouse_position(point(x, view.center().y)).0;
        value.floor_char_boundary(at)
    };
    let mut out = vec![];
    let mut add = |at: usize, c: char, far: &dyn Fn(Pixels) -> Pixels| {
        let r = at..at + c.len_utf8();
        let Some(b) = i.range_to_bounds(&r) else { return false };
        let part = f32::from(far(b.center().x)) / FADE;
        if part < 1. {
            // In steps, or every small move is a change.
            out.push((r, ((part * 16.).round() / 16.).clamp(0.06, 1.)));
        }
        part < 1.
    };
    if start < view.left() - px(1.) {
        let from = near(view.left());
        for (n, c) in value[from..].char_indices() {
            if !add(from + n, c, &|x| x - view.left()) {
                break;
            }
        }
    }
    if end > view.right() + px(1.) {
        let to = near(view.right());
        for (at, c) in value[..to].char_indices().rev() {
            if !add(at, c, &|x| view.right() - x) {
                break;
            }
        }
    }
    out.sort_by_key(|f| f.0.start);
    out
}

/// Colour the variables, and fade what is cut off.
pub fn paint(e: &Entity<InputState>, vars: impl Fn(&str) -> Vec<Range<usize>>, cx: &mut App) {
    let k = skin(cx);
    let i = e.read(cx);
    let (vars, fades) = (vars(&i.value()), fades(i));
    let mut out = vec![];
    let mut put = |r: Range<usize>, color: Hsla| {
        if !r.is_empty() {
            out.push(TextDecoration::new(r, HighlightStyle { color: Some(color), ..Default::default() }));
        }
    };
    for v in &vars {
        // Around the letters that fade.
        let mut from = v.start;
        for (r, _) in fades.iter().filter(|(r, _)| r.start >= v.start && r.end <= v.end) {
            put(from..r.start, k.accent);
            from = r.end;
        }
        put(from..v.end, k.accent);
    }
    for (r, a) in fades {
        let on = vars.iter().any(|v| v.contains(&r.start));
        put(r, if on { k.accent } else { k.text }.opacity(a));
    }
    out.sort_by_key(|d| d.range.start);
    e.update(cx, |i, cx| i.set_decorations(out, cx));
}

/// One frame on the way to where the pointer is.
fn step(e: &Entity<InputState>, window: &Window, cx: &mut App) {
    let id = e.entity_id();
    if !cx.global::<Glides>().0.contains_key(&id) {
        return;
    }
    let focused = e.focus_handle(cx).is_focused(window);
    let i = e.read(cx);
    let (found, now) = (extent(i), i.scroll_offset().x);
    let animations = settings(cx).animations;
    let glides = &mut cx.global_mut::<Glides>().0;
    let (Some(_), false, Some(g)) = (found, focused, glides.get_mut(&id)) else {
        glides.remove(&id);
        return;
    };
    let to = g.end * g.to;
    let left = to - now;
    g.stuck = if (now - g.was).abs() < px(0.05) { g.stuck + 1 } else { 0 };
    if left.abs() < px(0.6) || g.stuck > 4 {
        if g.last {
            glides.remove(&id);
        }
        return;
    }
    // A late frame moves further, but never jumps.
    let dt = g.at.elapsed().as_secs_f32().clamp(1. / 144., 1. / 30.);
    (g.at, g.was) = (Instant::now(), now);
    let part = if animations { 1. - (-SPEED * dt).exp() } else { 1. };
    e.update(cx, |i, cx| i.set_scroll_offset(point(now + left * part, px(0.)), cx));
}

fn aim(e: &Entity<InputState>, to: f32, last: bool, cx: &mut App) {
    let now = e.read(cx).scroll_offset().x;
    let glides = &mut cx.global_mut::<Glides>().0;
    let end = glides.get(&e.entity_id()).map_or(now, |g| g.end);
    glides.insert(e.entity_id(), Glide { end, to, at: Instant::now(), was: px(f32::MAX), stuck: 0, last });
    e.update(cx, |_, cx| cx.notify());
}

/// `el` is the drawn field `e`.
pub fn soft(
    e: &Entity<InputState>,
    el: impl IntoElement,
    vars: impl Fn(&str) -> Vec<Range<usize>> + 'static,
) -> impl IntoElement {
    let (drawn, over, out) = (e.clone(), e.clone(), e.clone());
    let before = move |_: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
        step(&drawn, window, cx);
        paint(&drawn, &vars, cx);
    };
    div()
        .id(("soft", e.entity_id()))
        .relative()
        .w_full()
        .min_w_0()
        .child(canvas(before, |_, _, _, _| {}).absolute().size_full())
        .child(el)
        .on_mouse_move(move |ev, window, cx| {
            if !settings(cx).glide {
                return;
            }
            let Some((view, start, end)) = extent(over.read(cx)) else { return };
            let fits = end - start <= view.size.width + px(1.);
            if fits || ev.pressed_button.is_some() || over.focus_handle(cx).is_focused(window) {
                return;
            }
            // The outer tenths are the ends, so both are easy to reach.
            let at = (ev.position.x - view.left()) / view.size.width;
            aim(&over, ((at - 0.1) / 0.8).clamp(0., 1.), false, cx);
        })
        .on_hover(move |on, _, cx| {
            if !on && cx.global::<Glides>().0.contains_key(&out.entity_id()) {
                aim(&out, 1., true, cx);
            }
        })
}

/// Forget a field that is gone.
pub fn forget(id: EntityId, cx: &mut App) {
    cx.global_mut::<Glides>().0.remove(&id);
}

#[cfg(test)]
mod tests {
    use super::fades;
    use crate::suggest;
    use gpui_kit::TestSupportExt as _;
    use gpui_kit::component::input::{Input, InputState};
    use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
    use gpui_kit::{
        AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
        Styled as _, TestAppContext, Window, div, point, px, size,
    };

    struct One(Entity<InputState>);

    impl Render for One {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let field = suggest::field(&self.0, Input::new(&self.0), cx);
            div().p_4().child(div().id("one").test_support().w(px(160.)).child(field))
        }
    }

    #[gpui_kit::test]
    fn a_long_text_fades_and_glides(cx: &mut TestAppContext) {
        crate::window_tests::open("soft", cx);
        let mut field = None;
        let w = cx.open_window(size(px(400.), px(200.)), |window, cx| {
            let long = "https://{{host}}/a/very/long/path/that/never/fits?with={{more}}";
            let e = suggest::line(long, "", "", window, cx);
            field = Some(e.clone());
            let one = cx.new(|_| One(e));
            gpui_kit::base::Root::new(one, window, cx)
        });
        let field = field.unwrap();
        // Where the text is after a while with the pointer at `x`, and which letters are soft.
        let rest = |x: f32, cx: &mut TestAppContext| {
            cx.update_window(w.into(), |_, window, cx| {
                window.render_frame(cx);
                let b = window.find("one").bounds();
                window.pointer_move(point(b.left() + px(x), b.center().y), None, cx);
                for _ in 0..400 {
                    window.render_frame(cx);
                }
                let i = field.read(cx);
                let soft: Vec<_> = fades(i).into_iter().map(|f| f.0.start).collect();
                assert!(!soft.is_empty() && i.decorations().iter().any(|d| d.range.start == soft[0]));
                (i.scroll_offset().x, soft)
            })
            .unwrap()
        };
        let len = 63;
        // Untouched it shows the end, soft on the left.
        let (end, soft) = rest(300., cx);
        assert!(end < px(-100.), "{end:?}");
        assert!(soft.iter().all(|at| (20..len - 5).contains(at)), "{soft:?}");
        // At its left end the start comes in, soft on the right.
        let (start, soft) = rest(4., cx);
        assert!(start.abs() < px(1.), "{start:?}");
        assert!(soft.iter().all(|at| (5..40).contains(at)), "{soft:?}");
        // Gone, it goes back.
        let (back, _) = rest(300., cx);
        assert!((back - end).abs() < px(1.), "{back:?} {end:?}");
        // Switched off it stays where it is.
        cx.update(|cx| crate::settings_view::edit(cx, |s| s.glide = false));
        let (still, _) = rest(4., cx);
        assert!((still - end).abs() < px(1.), "{still:?} {end:?}");
    }
}
