//! Suggestions while typing, and the colour of `{{variables}}`. Code editors use the library's own menu; single-line
//! fields have none, so they get the small list drawn here. What to offer is decided
//! in `api_er_core::complete`.

use crate::peek;
use crate::soft;
use crate::state::{settings, state};
use crate::theme::Skin;
use crate::ui::*;
use crate::zoom::zooms;
use api_er_core::Id;
use api_er_core::complete::{Hint, Offer, script as in_script, variables};
use api_er_core::insights::{self, Token};
use api_er_core::vars::spans;
use gpui_kit::component::Theme;
use gpui_kit::component::input::{
    CompletionProvider, Enter, Escape, IndentInline, MoveDown, MoveUp, Rope, RopeExt as _, TextDecoration,
    highlight_contains,
};
use lsp_types::{CompletionContext, CompletionItem, CompletionResponse, CompletionTextEdit, TextEdit};
use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;

/// How far around the caret a `{{name}}` is looked for. Bodies can be megabytes.
const NEAR: usize = 200;
const ROW: f32 = 1.75;
/// Variables further into a body than this stay uncoloured, so huge ones type fast.
const COLOURED: usize = 256 * 1024;

fn colours(text: &str, cx: &App) -> Vec<TextDecoration> {
    let style = HighlightStyle { color: Some(skin(cx).accent), ..Default::default() };
    spans(text).into_iter().map(|r| TextDecoration::new(r, style)).collect()
}

// ---- code editors ----------------------------------------------------------------

struct Source {
    /// The request or folder whose collection variables count.
    owner: Id,
    script: bool,
}

impl CompletionProvider for Source {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let known = state(cx).read(cx).known(&self.owner);
        let (base, offer) = if self.script {
            (0, in_script(&text.to_string(), offset, &known))
        } else {
            let (mut from, mut to) = (offset.saturating_sub(NEAR), (offset + NEAR).min(text.len()));
            while !text.is_char_boundary(from) {
                from -= 1;
            }
            while !text.is_char_boundary(to) {
                to += 1;
            }
            (from, variables(&text.slice(from..to).to_string(), offset - from, &known))
        };
        answer(text, base, offer)
    }

    /// Always ask: an empty answer is what closes the menu.
    fn is_completion_trigger(&self, _: usize, _: &str, _: &mut App) -> bool {
        true
    }
}

/// An offer for the text from `base` on, in the words of the editor.
fn answer(text: &Rope, base: usize, offer: Option<Offer>) -> Task<Result<CompletionResponse>> {
    let Offer { range, query, hints } = offer.unwrap_or_default();
    let range = lsp_types::Range {
        start: text.offset_to_position(base + range.start),
        end: text.offset_to_position(base + range.end),
    };
    let items = hints
        .into_iter()
        .map(|h| CompletionItem {
            label: h.label,
            detail: match (h.note.is_empty(), h.detail.is_empty()) {
                (true, true) => None,
                (true, false) => Some(h.detail),
                _ => Some(format!("{}  ·  {}", short(&h.note, 24), h.detail)),
            },
            filter_text: Some(query.clone()),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit { range, new_text: h.insert })),
            ..Default::default()
        })
        .collect();
    Task::ready(Ok(CompletionResponse::Array(items)))
}

/// A CloudWatch Logs Insights query.
struct Query;

impl CompletionProvider for Query {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _: CompletionContext,
        _: &mut Window,
        _: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        answer(text, 0, insights::suggest(&text.to_string(), offset))
    }

    fn is_completion_trigger(&self, _: usize, _: &str, _: &mut App) -> bool {
        true
    }
}

fn short(v: &str, most: usize) -> String {
    let mut s: String = v.chars().take(most).map(|c| if c.is_control() { ' ' } else { c }).collect();
    if s.len() < v.len() {
        s.push('…');
    }
    s
}

fn with_source(
    value: &str,
    lang: &str,
    source: impl CompletionProvider + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Entity<EditorState> {
    let e = editor(value, lang, window, cx);
    e.update(cx, |e, _| {
        let lsp = e.lsp_mut();
        lsp.completion_provider = Some(Rc::new(source));
        lsp.completion_menu.max_width = px(420.);
        lsp.set_completion_highlighter(Rc::new(|_, item| {
            highlight_contains(item.filter_text.as_deref().unwrap_or(""), item)
        }));
    });
    e
}

/// An editor for a script: knows `pm`, variables and the names used in it.
pub fn script(value: &str, owner: &str, window: &mut Window, cx: &mut App) -> Entity<EditorState> {
    let e = with_source(value, "javascript", Source { owner: owner.into(), script: true }, window, cx);
    peek::register(&e, owner, true, cx);
    e
}

/// An editor for text that may hold `{{variables}}`.
pub fn text(value: &str, lang: &str, owner: &str, window: &mut Window, cx: &mut App) -> Entity<EditorState> {
    let e = with_source(value, lang, Source { owner: owner.into(), script: false }, window, cx);
    peek::register(&e, owner, false, cx);
    painted(&e, colours, cx);
    e
}

/// An editor for a CloudWatch Logs Insights query.
pub fn query(value: &str, window: &mut Window, cx: &mut App) -> Entity<EditorState> {
    let e = with_source(value, "text", Query, window, cx);
    peek::register(&e, "", false, cx);
    painted(&e, query_colours, cx);
    e
}

fn query_colours(text: &str, cx: &App) -> Vec<TextDecoration> {
    let k = skin(cx);
    let syntax = &Theme::global(cx).highlight_theme.style.syntax;
    let style = |t: Token| match t {
        Token::Command => HighlightStyle {
            color: Some(k.accent),
            font_weight: Some(FontWeight::BOLD),
            ..Default::default()
        },
        Token::Comment => HighlightStyle { color: Some(k.muted), ..Default::default() },
        Token::Function => syntax.style("function").unwrap_or_default(),
        Token::Word => syntax.style("keyword").unwrap_or_default(),
        Token::Field => syntax.style("property").unwrap_or_default(),
        Token::Text | Token::Regex => syntax.style("string").unwrap_or_default(),
        Token::Number => syntax.style("number").unwrap_or_default(),
    };
    insights::marks(text).into_iter().map(|(r, t)| TextDecoration::new(r, style(t))).collect()
}

/// Keep the colours in step with the text and the look.
fn painted(
    e: &Entity<EditorState>,
    colours: impl Fn(&str, &App) -> Vec<TextDecoration> + 'static,
    cx: &mut App,
) {
    let marks = e.update(cx, |e, cx| {
        // A new look has new colours.
        cx.observe_global::<Skin>(|_, cx| cx.notify()).detach();
        e.create_decorations_collection(vec![], cx)
    });
    let last = Rc::new(std::cell::Cell::new(skin(cx).accent));
    let paint = move |e: Entity<EditorState>, cx: &mut App| {
        let text = e.read(cx).text();
        let mut to = text.len().min(COLOURED);
        while !text.is_char_boundary(to) {
            to -= 1;
        }
        let new = colours(&text.slice(..to).to_string(), cx);
        // `set` always notifies, which leads back here: only call it for a real change.
        let ranges: Vec<_> = new.iter().map(|d| d.range.clone()).collect();
        let accent = skin(cx).accent;
        if marks.get_ranges(cx) != ranges || (last.replace(accent) != accent && !new.is_empty()) {
            marks.set(new, cx);
        }
    };
    paint(e.clone(), cx);
    cx.observe(e, paint).detach();
}

/// Draw such an editor. Tab takes a suggestion too, not only Enter.
pub fn code(e: &Entity<EditorState>, cx: &App) -> Stateful<Div> {
    let open = e.read(cx).completion_menu_state().open;
    let target = e.clone();
    let base = zooms(div().size_full().child(area(e).h(relative(1.))), cx);
    peek::under(e, base, !open, cx).when(open, |d| {
        d.capture_action(move |_: &IndentInline, window, cx| {
            let enter = Box::new(Enter { secondary: false, shift: false });
            if target.update(cx, |e, cx| e.route_overlay_action(enter, window, cx)) {
                cx.stop_propagation();
            }
        })
    })
}

// ---- single-line fields ------------------------------------------------------------

struct List {
    id: usize,
    field: EntityId,
    offer: Offer,
    /// The offer is values sent before under this name.
    past: Option<String>,
    /// Caret position the offer was made for; once it moves on, the list is stale.
    caret: usize,
    /// Past values start with none picked, so Enter and Tab do what they always do.
    at: Option<usize>,
    /// Where it was last drawn.
    left: Cell<Pixels>,
    scroll: UniformListScrollHandle,
}

#[derive(Default)]
struct Lists {
    /// The one open list. Only the focused field can have it.
    open: Option<List>,
    /// The last one, while it fades.
    gone: Option<List>,
    count: usize,
    /// For fields that remember their values: the field that names them.
    names: HashMap<EntityId, WeakEntity<InputState>>,
    /// What was just picked, which needs no suggestions.
    picked: Option<(EntityId, String)>,
}

impl Global for Lists {}

pub fn init(cx: &mut App) {
    cx.set_global(Lists::default());
    crate::float::init(cx);
    crate::zoom::init(cx);
    crate::wheel::init(cx);
    soft::init(cx);
    peek::init(cx);
}

/// What gets the accent colour in a field.
pub type Marks = fn(&str) -> Vec<Range<usize>>;

/// A single-line field that may hold `{{variables}}`. Draw it with [`field`].
pub fn line(
    value: &str,
    placeholder: &str,
    owner: &str,
    window: &mut Window,
    cx: &mut App,
) -> Entity<InputState> {
    marked_line(value, placeholder, owner, spans, window, cx)
}

/// The same with colours of its own. Draw it with [`marked_field`] and the same `marks`.
pub fn marked_line(
    value: &str,
    placeholder: &str,
    owner: &str,
    marks: Marks,
    window: &mut Window,
    cx: &mut App,
) -> Entity<InputState> {
    let e = input(value, placeholder, window, cx);
    peek::register(&e, owner, false, cx);
    e.update(cx, |_, cx| cx.observe_global::<Skin>(|_, cx| cx.notify()).detach());
    let paint = move |e: Entity<InputState>, cx: &mut App| soft::paint(&e, marks, cx);
    paint(e.clone(), cx);
    cx.observe(&e, paint).detach();
    let owner = owner.to_owned();
    window
        .subscribe(&e, cx, move |e, event: &InputEvent, window, cx| match event {
            InputEvent::Change if e.focus_handle(cx).is_focused(window) => {
                let known = state(cx).read(cx).known(&owner);
                let i = e.read(cx);
                let value = i.value();
                let picked = cx.global_mut::<Lists>().picked.take();
                if picked.is_some_and(|p| p.0 == e.entity_id() && p.1 == value.as_str()) {
                    return;
                }
                match variables(&value, e.read(cx).cursor(), &known) {
                    Some(offer) => open(&e, offer, None, cx),
                    None if open_past(&e, false, cx) => {}
                    None => close(&e, cx),
                }
            }
            InputEvent::Focus if e.read(cx).text().len() == 0 => {
                open_past(&e, true, cx);
            }
            InputEvent::Blur => close(&e, cx),
            _ => {}
        })
        .detach();
    e
}

/// Offer in `value` what was sent before under the name in the field `name`.
pub fn remembers(value: &Entity<InputState>, name: &Entity<InputState>, cx: &mut App) {
    let id = value.entity_id();
    cx.global_mut::<Lists>().names.insert(id, name.downgrade());
    cx.observe_release(value, move |_, cx| {
        cx.global_mut::<Lists>().names.remove(&id);
    })
    .detach();
}

fn open(e: &Entity<InputState>, offer: Offer, past: Option<String>, cx: &mut App) {
    let (field, caret) = (e.entity_id(), e.read(cx).cursor());
    let l = cx.global_mut::<Lists>();
    // The same one goes on while typing, so it does not play its entrance again.
    let same = l.open.as_ref().filter(|o| o.field == field && o.past.is_some() == past.is_some());
    let id = same.map(|o| o.id).unwrap_or_else(|| {
        l.count += 1;
        l.count
    });
    let at = past.is_none().then_some(0);
    let (left, scroll) = Default::default();
    l.open = Some(List { id, field, offer, past, caret, at, left, scroll });
    e.update(cx, |_, cx| cx.notify());
}

/// Offer the values sent before that fit what is typed, or `all`. `false` if there is none.
fn open_past(e: &Entity<InputState>, all: bool, cx: &mut App) -> bool {
    let i = e.read(cx);
    if !settings(cx).past_values || i.presentation().is_masked() {
        return false;
    }
    let name = cx.global::<Lists>().names.get(&e.entity_id()).and_then(|n| n.upgrade());
    let Some(name) = name.map(|n| n.read(cx).value().to_string()) else { return false };
    let value = i.value();
    let mut found = state(cx).read(cx).past.offer(&name, if all { "" } else { &value });
    found.retain(|v| v != value.as_str());
    if found.is_empty() {
        return false;
    }
    let hint =
        |v: String| Hint { label: short(&v, 200), detail: String::new(), note: String::new(), insert: v };
    let hints = found.into_iter().map(hint).collect();
    open(e, Offer { range: 0..value.len(), query: String::new(), hints }, Some(name), cx);
    true
}

fn is_open(e: &Entity<InputState>, cx: &App) -> bool {
    let l = &cx.global::<Lists>().open;
    l.as_ref().is_some_and(|l| l.field == e.entity_id() && l.caret == e.read(cx).cursor())
}

fn close(e: &Entity<InputState>, cx: &mut App) {
    let fades = settings(cx).animations;
    let l = cx.global_mut::<Lists>();
    let Some(gone) = l.open.take_if(|l| l.field == e.entity_id()) else { return };
    e.update(cx, |_, cx| cx.notify());
    if !fades {
        return;
    }
    let id = gone.id;
    cx.global_mut::<Lists>().gone = Some(gone);
    let e = e.downgrade();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(LEAVE).await;
        cx.update(|cx| {
            if cx.global_mut::<Lists>().gone.take_if(|g| g.id == id).is_some() {
                let _ = e.update(cx, |_, cx| cx.notify());
            }
        });
    })
    .detach();
}

fn step(e: &Entity<InputState>, by: isize, cx: &mut App) {
    let Some(l) = &mut cx.global_mut::<Lists>().open else { return };
    let from = l.at.map_or(if by > 0 { -1 } else { 0 }, |at| at as isize);
    let at = (from + by).rem_euclid(l.offer.hints.len().max(1) as isize) as usize;
    l.at = Some(at);
    l.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
    e.update(cx, |_, cx| cx.notify());
    cx.stop_propagation();
}

/// Take the one picked. With none picked the key does what it always does.
fn accept(e: &Entity<InputState>, at: Option<usize>, window: &mut Window, cx: &mut App) {
    let l = &cx.global::<Lists>().open;
    let picked =
        l.as_ref().and_then(|l| Some((l.offer.range.clone(), l.offer.hints.get(at?)?.insert.clone())));
    close(e, cx);
    let Some((range, new)) = picked else { return };
    e.update(cx, |i, cx| {
        i.set_selected_range(range, cx);
        i.replace(new, window, cx);
    });
    let value = e.read(cx).value().to_string();
    cx.global_mut::<Lists>().picked = Some((e.entity_id(), value));
    cx.stop_propagation();
}

fn at(cx: &App) -> Option<usize> {
    cx.global::<Lists>().open.as_ref()?.at
}

/// Never offer the `ix`th value again.
fn forget(e: &Entity<InputState>, ix: usize, cx: &mut App) {
    let Some(l) = &mut cx.global_mut::<Lists>().open else { return };
    let Some(name) = l.past.clone().filter(|_| ix < l.offer.hints.len()) else { return };
    let value = l.offer.hints.remove(ix).insert;
    l.at = None;
    if l.offer.hints.is_empty() {
        close(e, cx);
    }
    state(cx).update(cx, |s, cx| s.forget_past(Some((&name, &value)), cx));
    e.update(cx, |_, cx| cx.notify());
}

/// `el` is the drawn field for `e`; this adds the list under it while there is one.
pub fn field(e: &Entity<InputState>, el: Input, cx: &App) -> Stateful<Div> {
    marked_field(e, el, spans, cx)
}

pub fn marked_field(e: &Entity<InputState>, el: Input, marks: Marks, cx: &App) -> Stateful<Div> {
    let open = is_open(e, cx);
    let target = e.clone();
    // Before the field in the same frame, so a pane being resized always shows ends.
    let ends = move |b: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
        if peek::resized(target.entity_id(), b.size.width, cx) && !target.focus_handle(cx).is_focused(window)
        {
            show_end(&target, cx);
        }
    };
    let base = div()
        .relative()
        .w_full()
        .min_w_0()
        .child(canvas(ends, |_, _, _, _| {}).absolute().size_full())
        .child(soft::soft(e, el, marks));
    let base = peek::under(e, base, !open, cx);
    let l = cx.global::<Lists>();
    if !open {
        let down = e.clone();
        let gone = l.gone.as_ref().filter(|g| g.field == e.entity_id());
        return base
            .when(l.names.contains_key(&e.entity_id()), |d| {
                d.capture_action(move |_: &MoveDown, _, cx| {
                    if open_past(&down, true, cx) {
                        cx.stop_propagation()
                    }
                })
            })
            .children(gone.map(|g| list(e, g, true, cx)));
    }
    let (up, down, enter, tab, escape) = (e.clone(), e.clone(), e.clone(), e.clone(), e.clone());
    base.capture_action(move |_: &MoveUp, _, cx| step(&up, -1, cx))
        .capture_action(move |_: &MoveDown, _, cx| step(&down, 1, cx))
        .capture_action(move |_: &Enter, w, cx| accept(&enter, at(cx), w, cx))
        .capture_action(move |_: &IndentInline, w, cx| accept(&tab, at(cx), w, cx))
        .capture_action(move |_: &Escape, _, cx| {
            close(&escape, cx);
            cx.stop_propagation();
        })
        .children(l.open.as_ref().map(|l| list(e, l, false, cx)))
}

fn list(e: &Entity<InputState>, l: &List, leaving: bool, cx: &App) -> impl IntoElement + use<> {
    let k = skin(cx);
    let i = e.read(cx);
    let area = i.input_bounds();
    // Under the first letter of the name, so the list stays put while typing.
    let start = l.offer.range.start;
    let known = leaving.then(|| l.left.get());
    let x = known.unwrap_or_else(|| {
        i.range_to_bounds(&(start..start))
            .map(|b| b.left())
            .or_else(|| i.cursor_layout().map(|c| c.0.left()))
            .unwrap_or(area.left())
            .clamp(area.left(), area.right().max(area.left()))
    });
    l.left.set(x);
    let hints: Rc<[Hint]> = l.offer.hints.clone().into();
    let (n, at, target) = (hints.len(), l.at, e.clone());
    let past = l.past.is_some();
    let note = at.and_then(|at| hints.get(at)).map(|h| short(&h.note, 160)).filter(|n| !n.is_empty());
    let rows = uniform_list("suggestions", n, move |range: Range<usize>, _, _| {
        range
            .filter_map(|ix| {
                let h = hints.get(ix)?;
                let (target, gone) = (target.clone(), target.clone());
                Some(
                    h_flex()
                        .id(("offer", ix))
                        .group("offer")
                        .w_full()
                        .h(rems(ROW))
                        .px_2()
                        .gap_4()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .map(|d| {
                            if Some(ix) == at {
                                d.bg(k.accent.opacity(0.2))
                            } else {
                                d.hover(|d| d.bg(k.raised))
                            }
                        })
                        .child(
                            div()
                                .map(|d| {
                                    if past {
                                        d.flex_1().min_w_0()
                                    } else {
                                        d.flex_none().max_w(relative(0.5))
                                    }
                                })
                                .truncate()
                                .font_family(CODE_FONT)
                                .child(h.label.clone()),
                        )
                        .when(!past, |d| {
                            d.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(k.muted)
                                    .font_family(CODE_FONT)
                                    .child(short(&h.note, 60)),
                            )
                            .child(div().flex_none().text_xs().text_color(k.muted).child(h.detail.clone()))
                        })
                        .when(past, |d| {
                            d.child(
                                div()
                                    .id("forget")
                                    .flex_none()
                                    .rounded(px(4.))
                                    .text_color(k.muted)
                                    .invisible()
                                    .group_hover("offer", |d| d.visible())
                                    .hover(|d| d.text_color(k.text))
                                    .child(icon(IconName::X).xsmall())
                                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                        window.prevent_default();
                                        cx.stop_propagation();
                                        forget(&gone, ix, cx);
                                    }),
                            )
                        })
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            // Keep the focus in the field.
                            window.prevent_default();
                            accept(&target, Some(ix), window, cx);
                        })
                        .test_support(),
                )
            })
            .collect()
    })
    .track_scroll(&l.scroll)
    .h(rems(ROW * n.min(8) as f32));
    let card = v_flex()
        .when(!leaving, |d| d.occlude())
        .w(rems(32.))
        .p_1()
        .rounded(px(9.))
        .bg(k.surface)
        .border_1()
        .border_color(k.border)
        .shadow_md()
        .text_sm()
        .text_color(k.text)
        .child(rows)
        .when_some(note, |d, note| {
            d.child(
                div()
                    .mt_1()
                    .px_2()
                    .py_1()
                    .border_t_1()
                    .border_color(k.border)
                    .text_xs()
                    .text_color(k.muted)
                    .font_family(CODE_FONT)
                    .line_clamp(3)
                    .child(note),
            )
        });
    let card = if leaving { unpop(("unlist", l.id), card, cx) } else { pop(("list", l.id), card, cx) };
    deferred(
        anchored().position(point(x, area.bottom() + px(12.))).snap_to_window_with_margin(px(8.)).child(card),
    )
    .with_priority(1)
}
