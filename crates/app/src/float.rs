//! What opens over the window: menus and tooltips. The library drops its own the moment they
//! close, so they are kept here, where they can fade out. Its menu is still the one drawn.

use crate::ui::*;
use gpui_kit::base::input::InputBaseState;
use gpui_kit::component::input::{Copy, Cut, InputModeKind, Paste, SelectAll};
use gpui_kit::component::menu::{PopupMenu, ShowContextMenu};
use gpui_kit::component::native_menu::NativeMenu;
use std::time::Instant;

/// Resting on a button this long shows its tooltip.
const REST: Duration = Duration::from_millis(400);
/// The next tooltip comes at once when the last one went this short ago.
const SOON: Duration = Duration::from_millis(300);

enum What {
    /// The menu, the button it belongs to, and the field that gets the keyboard back.
    Menu(AnyView, Option<EntityId>, Option<FocusHandle>),
    Tip(SharedString),
}

struct Card {
    id: usize,
    what: What,
    at: Point<Pixels>,
    leaving: bool,
    _sub: Option<Subscription>,
}

#[derive(Default)]
pub struct Float {
    /// At most one menu and one tooltip that are not on their way out.
    cards: Vec<Card>,
    count: usize,
    /// The button whose menu this press closes. Its click must not open it again.
    pressed: Option<EntityId>,
    wait: Option<Task<()>>,
    left: Option<Instant>,
}

struct Handle(Entity<Float>);
impl Global for Handle {}

pub fn init(cx: &mut App) {
    let f = cx.new(|_| Float::default());
    cx.set_global(Handle(f));
}

/// To be drawn once, by the window.
pub fn float(cx: &App) -> Entity<Float> {
    cx.global::<Handle>().0.clone()
}

/// Where a menu opens, and the button it belongs to.
pub struct Spot {
    pub at: Point<Pixels>,
    pub of: Option<EntityId>,
}

pub type Fill = Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

/// Whether a menu is open that gives the keyboard back to this field. The field has lost it only
/// for a moment then.
pub fn holds(field: &FocusHandle, cx: &App) -> bool {
    let holds = |c: &Card| matches!(&c.what, What::Menu(_, _, Some(b)) if b == field && !c.leaving);
    cx.global::<Handle>().0.read(cx).cards.iter().any(holds)
}

/// Open the usual menu.
pub fn menu(fill: Fill, spot: Spot, back: Option<FocusHandle>, window: &mut Window, cx: &mut App) {
    let to = back.clone();
    let menu = PopupMenu::build(window, cx, move |m, w, cx| {
        let m = match to {
            Some(h) => m.action_context(h),
            None => m,
        };
        fill(m, w, cx)
    });
    if !menu.read(cx).is_empty() {
        menu.focus_handle(cx).focus(window, cx);
        show(menu, spot, back, cx);
    }
}

/// Open any view as a menu. It takes the keyboard itself and says when it is done.
pub fn show<V: Render + EventEmitter<DismissEvent>>(
    view: Entity<V>,
    spot: Spot,
    back: Option<FocusHandle>,
    cx: &mut App,
) {
    float(cx).update(cx, |f, cx| {
        f.drop_tip(cx);
        f.leave(|c| matches!(c.what, What::Menu(..)), cx);
        let id = f.count;
        let _sub =
            Some(cx.subscribe(&view, move |f, _, _: &DismissEvent, cx| {
                f.leave(|c| c.id == id && !c.leaving, cx)
            }));
        f.add(What::Menu(view.into(), spot.of, back), spot.at, _sub, cx);
    })
}

/// Close the menu that is open, and give the keyboard back.
pub fn close(window: &mut Window, cx: &mut App) {
    float(cx).update(cx, |f, cx| {
        let back = f.cards.iter().find_map(|c| match &c.what {
            What::Menu(_, _, back) if !c.leaving => back.clone(),
            _ => None,
        });
        if let Some(b) = back {
            b.focus(window, cx);
        }
        f.leave(|c| matches!(c.what, What::Menu(..)), cx);
    })
}

/// The pointer came over something with a tooltip, or left it.
pub fn hover(on: bool, text: &SharedString, window: &mut Window, cx: &mut App) {
    let text = text.clone();
    float(cx).update(cx, |f, cx| {
        let had = f.cards.iter().any(|c| matches!(c.what, What::Tip(_)) && !c.leaving);
        f.drop_tip(cx);
        if had {
            f.left = Some(Instant::now());
        }
        if !on || f.cards.iter().any(|c| !c.leaving) {
            return;
        }
        let rest = if f.left.is_some_and(|l| l.elapsed() < SOON) { Duration::ZERO } else { REST };
        f.wait = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(rest).await;
            let _ = this.update_in(cx, |f, window, cx| {
                let at = window.mouse_position();
                // Below the pointer, or above it at the end of the window.
                let low = at.y + px(60.) > window.viewport_size().height;
                f.add(What::Tip(text), at + point(px(0.), px(if low { -38. } else { 20. })), None, cx);
            });
        }));
    })
}

impl Float {
    fn add(&mut self, what: What, at: Point<Pixels>, _sub: Option<Subscription>, cx: &mut Context<Self>) {
        // The button of an open menu looks pressed.
        if matches!(what, What::Menu(_, Some(_), _)) {
            cx.refresh_windows();
        }
        self.cards.push(Card { id: self.count, what, at, leaving: false, _sub });
        self.count += 1;
        cx.notify();
    }

    fn drop_tip(&mut self, cx: &mut Context<Self>) {
        self.wait = None;
        self.leave(|c| matches!(c.what, What::Tip(_)), cx);
    }

    fn leave(&mut self, which: impl Fn(&Card) -> bool, cx: &mut Context<Self>) {
        let mut ids = vec![];
        for c in self.cards.iter_mut().filter(|c| !c.leaving) {
            if which(c) {
                c.leaving = true;
                ids.push(c.id);
                if matches!(c.what, What::Menu(_, Some(_), _)) {
                    cx.refresh_windows();
                }
            }
        }
        if ids.is_empty() {
            return;
        }
        cx.notify();
        if !crate::state::settings(cx).animations {
            return self.cards.retain(|c| !ids.contains(&c.id));
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LEAVE).await;
            let _ = this.update(cx, |f, cx| {
                f.cards.retain(|c| !ids.contains(&c.id));
                cx.notify();
            });
        })
        .detach();
    }

    fn open_for(&self, button: EntityId) -> bool {
        self.cards.iter().any(|c| matches!(c.what, What::Menu(_, Some(b), _) if b == button) && !c.leaving)
    }
}

impl Render for Float {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let me = cx.entity();
        let tip = self.wait.is_some();
        // A press or a turn of the wheel ends a tooltip, also one of something that is gone since.
        let watch = move |_: Bounds<Pixels>, _: (), window: &mut Window, _: &mut App| {
            let (a, b) = (me.clone(), me.clone());
            window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    a.update(cx, |f, cx| f.drop_tip(cx))
                }
            });
            window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    b.update(cx, |f, cx| f.drop_tip(cx))
                }
            });
        };
        div().absolute().when(tip, |d| d.child(canvas(|_, _, _| (), watch).absolute())).children(
            self.cards.iter().map(|c| {
                let body = match &c.what {
                    What::Menu(v, ..) => div().relative().child(v.clone()),
                    What::Tip(t) => div()
                        .max_w(rems(26.))
                        .px_2()
                        .py_1()
                        .rounded(px(7.))
                        .bg(k.surface)
                        .border_1()
                        .border_color(k.border)
                        .shadow_md()
                        .text_sm()
                        .text_color(k.text)
                        .child(t.clone()),
                };
                let el = if c.leaving {
                    // A second click must not hit what is on its way out.
                    let menu = matches!(c.what, What::Menu(..));
                    let shield = || div().absolute().inset_0().occlude();
                    unpop(("card-out", c.id), body.when(menu, |d| d.child(shield())), cx)
                } else {
                    pop(("card-in", c.id), body, cx)
                };
                deferred(anchored().position(c.at).snap_to_window_with_margin(px(8.)).child(el))
                    .with_priority(gpui_kit::base::TOP_PRIORITY - 1)
            }),
        )
    }
}

// ---- opening them ------------------------------------------------------------------

type Open = Rc<dyn Fn(Spot, &mut Window, &mut App)>;

/// A button with a menu under it.
#[derive(IntoElement)]
pub struct Dropdown {
    button: Button,
    open: Open,
}

pub trait DropdownMenu: Sized {
    /// Open what `open` shows at the given spot.
    fn dropdown(self, open: impl Fn(Spot, &mut Window, &mut App) + 'static) -> Dropdown;

    fn dropdown_menu(
        self,
        f: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> Dropdown {
        let f: Fill = Rc::new(f);
        self.dropdown(move |spot, window, cx| menu(f.clone(), spot, window.focused(cx), window, cx))
    }
}

impl DropdownMenu for Button {
    fn dropdown(self, open: impl Fn(Spot, &mut Window, &mut App) + 'static) -> Dropdown {
        Dropdown { button: self, open: Rc::new(open) }
    }
}

impl RenderOnce for Dropdown {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.button.interactivity().element_id.clone();
        let key = SharedString::from(format!("menu-of-{id:?}"));
        let place = window.use_keyed_state(key, cx, |_, _| Bounds::<Pixels>::default());
        let me = place.entity_id();
        let on = float(cx).read(cx).open_for(me);
        let (measured, open) = (place.clone(), self.open);
        let button = if on { self.button.selected(true) } else { self.button };
        div()
            .relative()
            .child(
                canvas(move |b, _, cx| measured.update(cx, |p, _| *p = b), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .capture_any_mouse_down(move |_, _, cx| {
                float(cx).update(cx, |f, _| f.pressed = f.open_for(me).then_some(me))
            })
            .child(button.on_click(move |_, window, cx| {
                cx.stop_propagation();
                if float(cx).update(cx, |f, _| f.pressed.take()) != Some(me) {
                    let at = place.read(cx).bottom_left() + point(px(0.), px(4.));
                    open(Spot { at, of: Some(me) }, window, cx)
                }
            }))
    }
}

pub trait ContextMenuExt: InteractiveElement + Sized {
    /// What a right click opens.
    fn context_menu(
        self,
        f: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> Self {
        let f: Fill = Rc::new(f);
        let open = move |at: Point<Pixels>, window: &mut Window, cx: &mut App| {
            cx.stop_propagation();
            let f = f.clone();
            // The press itself still moves the focus.
            window.defer(cx, move |window, cx| {
                menu(f, Spot { at, of: None }, window.focused(cx), window, cx);
            })
        };
        let key = open.clone();
        self.on_mouse_down(MouseButton::Right, move |e, window, cx| open(e.position, window, cx))
            .on_action(move |_: &ShowContextMenu, window, cx| key(window.mouse_position(), window, cx))
    }
}

impl<E: InteractiveElement> ContextMenuExt for E {}

/// Cut, copy and paste for a field, in place of the menu the system would draw: the library
/// shows no menu at all when it is handed an empty one.
pub fn edit_menu<M: InputModeKind>(
    e: &Entity<InputBaseState<M>>,
) -> impl Fn(NativeMenu, &mut Window, &mut App) -> NativeMenu + 'static {
    let e = e.downgrade();
    move |none, window, cx| {
        let e = e.clone();
        window.defer(cx, move |window, cx| {
            let Some(e) = e.upgrade() else { return };
            let i = e.read(cx);
            let can = i.context_menu_capabilities();
            let (edit, copy) = (!can.is_disabled() && !can.is_readonly(), can.is_copyable());
            let empty = i.text().len() == 0;
            let mouse = window.mouse_position();
            // From the keyboard it opens at the caret.
            let at = if i.input_bounds().contains(&mouse) {
                mouse
            } else {
                i.cursor_layout().map_or(mouse, |c| c.0.bottom_left())
            };
            let fill: Fill = Rc::new(move |m, _, _| {
                let item = |name: &'static str, i: IconName, on: bool, a: Box<dyn Action>| {
                    PopupMenuItem::new(name).icon(icon(i)).disabled(!on).action(a)
                };
                let copies = item("Copy", IconName::Copy, copy, Box::new(Copy));
                let all = item("Select all", IconName::SquareDashed, !empty, Box::new(SelectAll));
                if !edit {
                    return m.item(copies).item(all);
                }
                m.item(item("Cut", IconName::Scissors, copy, Box::new(Cut)))
                    .item(copies)
                    .item(item("Paste", IconName::ClipboardPaste, true, Box::new(Paste)))
                    .separator()
                    .item(all)
            });
            let back = Some(e.focus_handle(cx));
            menu(fill, Spot { at, of: None }, back, window, cx);
        });
        none
    }
}

/// A tooltip that fades out again.
pub trait Tip: Sized {
    fn tip(self, text: impl Into<SharedString>) -> Self;
}

impl Tip for Button {
    fn tip(self, text: impl Into<SharedString>) -> Self {
        let text = text.into();
        self.on_hover(move |on, window, cx| hover(*on, &text, window, cx))
    }
}

impl Tip for Stateful<Div> {
    fn tip(self, text: impl Into<SharedString>) -> Self {
        let text = text.into();
        self.on_hover(move |on, window, cx| hover(*on, &text, window, cx))
    }
}
