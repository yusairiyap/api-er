//! Rest the pointer on a variable and a small card says what it is worth.
//! Fields register once and are drawn through [`under`].

use crate::state::state;
use crate::ui::*;
use api_er_core::Id;
use api_er_core::complete::{Meaning, Mention, mention};
use gpui_kit::base::input::InputBaseState;
use gpui_kit::component::input::InputModeKind;
use std::cell::Cell;
use std::collections::HashMap;

/// Passing over a variable shows nothing, resting on it does.
const REST: Duration = Duration::from_millis(250);
/// How far around the pointer a `{{name}}` is looked for. Bodies can be megabytes.
const NEAR: usize = 200;
/// A long value is cut here, the card is for a look only.
const MOST: usize = 600;

#[derive(Default)]
struct Peek {
    fields: HashMap<EntityId, Field>,
    count: usize,
    now: Option<Now>,
    /// The last card, while it fades.
    gone: Option<Now>,
}

impl Global for Peek {}

struct Field {
    /// Whose variables count here.
    owner: Id,
    script: bool,
    /// As last drawn.
    width: Cell<Pixels>,
}

struct Now {
    id: usize,
    field: EntityId,
    /// Range and name are of the whole text.
    what: Mention,
    at: Bounds<Pixels>,
    shown: bool,
    _rest: Option<Task<()>>,
}

pub fn init(cx: &mut App) {
    cx.set_global(Peek::default());
}

type InputOf<M> = Entity<InputBaseState<M>>;

pub fn register<M: InputModeKind>(e: &InputOf<M>, owner: &str, script: bool, cx: &mut App) {
    let id = e.entity_id();
    cx.global_mut::<Peek>().fields.insert(id, Field { owner: owner.into(), script, width: Cell::default() });
    cx.observe_release(e, move |_, cx| {
        crate::soft::forget(id, cx);
        let p = cx.global_mut::<Peek>();
        p.fields.remove(&id);
        p.now.take_if(|n| n.field == id);
        p.gone.take_if(|n| n.field == id);
    })
    .detach();
}

/// Whether the field is drawn at another width than before.
pub fn resized(field: EntityId, to: Pixels, cx: &App) -> bool {
    cx.global::<Peek>().fields.get(&field).is_some_and(|f| f.width.replace(to) != to)
}

fn close<M: InputModeKind>(e: &InputOf<M>, cx: &mut App) {
    let fades = crate::state::settings(cx).animations;
    let p = cx.global_mut::<Peek>();
    let Some(n) = p.now.take_if(|n| n.field == e.entity_id()) else { return };
    let id = n.id;
    p.gone = Some(n).filter(|n| n.shown && fades);
    if p.gone.is_some() {
        let e = e.downgrade();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(LEAVE).await;
            cx.update(|cx| {
                if cx.global_mut::<Peek>().gone.take_if(|n| n.id == id).is_some() {
                    let _ = e.update(cx, |_, cx| cx.notify());
                }
            });
        })
        .detach();
    }
    e.update(cx, |_, cx| cx.notify());
}

/// The variable at a place in the window.
fn find<M: InputModeKind>(
    e: &InputOf<M>,
    at: gpui_kit::Point<Pixels>,
    cx: &App,
) -> Option<(Mention, Bounds<Pixels>)> {
    let Field { owner, script, .. } = cx.global::<Peek>().fields.get(&e.entity_id())?;
    let i = e.read(cx);
    if i.presentation().is_masked() {
        return None;
    }
    let text = i.text();
    let offset = i.index_for_mouse_position(at).0;
    // Scripts are short, and what a quote means depends on everything before it.
    let (mut from, mut to) = if *script {
        (0, text.len())
    } else {
        (offset.saturating_sub(NEAR), (offset + NEAR).min(text.len()))
    };
    while !text.is_char_boundary(from) {
        from -= 1;
    }
    while !text.is_char_boundary(to) {
        to += 1;
    }
    let part = text.slice(from..to).to_string();
    let known = state(cx).read(cx).known(owner);
    // The nearest gap between two letters can be the one after the name.
    let before = part[..offset - from].char_indices().next_back().map(|c| c.0);
    let spots = [Some(offset - from), before];
    spots.into_iter().flatten().find_map(|spot| {
        let mut m = mention(&part, spot, *script, &known)?;
        m.range = m.range.start + from..m.range.end + from;
        let b = i.range_to_bounds(&m.range)?;
        // Over two rows when it wraps: then the nearest letter has to do.
        let wrapped =
            b.size.width <= px(0.) || b.size.height > i.cursor_layout().map_or(b.size.height, |c| c.1 * 1.5);
        if wrapped {
            let first = i.range_to_bounds(&(m.range.start..m.range.start + 2))?;
            return Some((m, first));
        }
        b.contains(&at).then_some((m, b))
    })
}

fn moved<M: InputModeKind>(e: &InputOf<M>, ev: &MouseMoveEvent, window: &mut Window, cx: &mut App) {
    let found = if ev.pressed_button.is_none() { find(e, ev.position, cx) } else { None };
    let Some((what, at)) = found else { return close(e, cx) };
    let field = e.entity_id();
    let now = &cx.global::<Peek>().now;
    if now
        .as_ref()
        .is_some_and(|n| n.field == field && n.what.range == what.range && n.what.name == what.name)
    {
        return;
    }
    // From one variable straight to the next needs no second rest.
    let shown = now.as_ref().is_some_and(|n| n.shown && n.field == field);
    let _rest = (!shown).then(|| {
        let e = e.downgrade();
        window.spawn(cx, async move |cx| {
            cx.background_executor().timer(REST).await;
            let _ = cx.update(|_, cx| {
                if let Some(n) = cx.global_mut::<Peek>().now.as_mut().filter(|n| n.field == field) {
                    n.shown = true;
                    let _ = e.update(cx, |_, cx| cx.notify());
                }
            });
        })
    });
    let p = cx.global_mut::<Peek>();
    p.count += 1;
    p.now = Some(Now { id: p.count, field, what, at, shown, _rest });
    e.update(cx, |_, cx| cx.notify());
}

/// `el` holds the drawn field `e`; this adds the card. `free`: nothing else is open there.
pub fn under<M: InputModeKind>(e: &InputOf<M>, el: Div, free: bool, cx: &App) -> Stateful<Div> {
    let (over, out, press, key, wheel) = (e.clone(), e.clone(), e.clone(), e.clone(), e.clone());
    let p = cx.global::<Peek>();
    let here = |n: &&Now| free && n.shown && n.field == e.entity_id();
    let now = p.now.as_ref().filter(here);
    let gone = p.gone.as_ref().filter(here);
    el.id(("peek", e.entity_id()))
        .on_mouse_move(move |ev, window, cx| moved(&over, ev, window, cx))
        .on_hover(move |on, _, cx| {
            if !on {
                close(&out, cx)
            }
        })
        .capture_any_mouse_down(move |_, _, cx| close(&press, cx))
        .capture_key_down(move |_, _, cx| close(&key, cx))
        .on_scroll(move |_, _, cx| close(&wheel, cx))
        .when_some(gone, |d, n| d.child(card(n, true, cx)))
        .when_some(now, |d, n| d.child(card(n, false, cx)))
}

fn card(n: &Now, leaving: bool, cx: &App) -> impl IntoElement + use<> {
    let k = skin(cx);
    let quiet = |s: &str| (s.to_owned(), false);
    let (from, dot, (value, code)) = match &n.what.is {
        Meaning::Known(v) => (
            v.origin,
            k.good,
            match &v.value {
                None => quiet("Secret, so it stays hidden"),
                Some(v) if v.is_empty() => quiet("Empty"),
                Some(v) => {
                    let mut s: String = v.chars().take(MOST).collect();
                    if s.len() < v.len() {
                        s.push('…');
                    }
                    (s, true)
                }
            },
        ),
        Meaning::Dynamic(like) => ("new every time", k.accent, (format!("Like {like}"), true)),
        Meaning::Unknown => ("not set", k.warn, quiet("Add it to the environment or the globals")),
    };
    let card = v_flex()
        .id("peek-card")
        .test_support()
        .aria_label(format!("{}: {value}", n.what.name))
        .min_w(rems(12.))
        .max_w(rems(30.))
        .px_3()
        .py_2()
        .gap_1()
        .rounded(px(9.))
        .bg(k.surface)
        .border_1()
        .border_color(k.border)
        .shadow_md()
        .text_sm()
        .text_color(k.text)
        .child(
            h_flex()
                .gap_4()
                .justify_between()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_family(CODE_FONT)
                        .text_color(k.accent)
                        .child(n.what.name.clone()),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .gap_1p5()
                        .text_xs()
                        .text_color(k.muted)
                        .child(div().size(rems(0.4)).rounded_full().bg(dot))
                        .child(from),
                ),
        )
        .child(
            div()
                .line_clamp(8)
                .map(|d| if code { d.font_family(CODE_FONT) } else { d.text_color(k.muted) })
                .child(value),
        );
    let below = n.at.bottom_left() + point(px(0.), px(6.));
    let card = if leaving { unpop(("peeked", n.id), card, cx) } else { pop(("peek", n.id), card, cx) };
    deferred(anchored().position(below).snap_to_window_with_margin(px(8.)).child(card)).with_priority(1)
}
