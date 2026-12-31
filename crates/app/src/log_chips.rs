//! The chips of what was entered in the filter: their menu, their colour and dragging them.

use super::{HUES, LogsView, clip_chip};
use crate::color_card::{self, MORE, swatch};
use crate::ui::*;
use api_er_core::logs::{Term, Use, move_term};
use gpui_kit::component::menu::PopupMenu;

/// A chip on its way to another place.
#[derive(Clone)]
pub struct DragChip {
    /// The logs it belongs to: it cannot be dropped in others.
    of: EntityId,
    at: usize,
    text: SharedString,
}

impl Render for DragChip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        div()
            .px_3()
            .py_1()
            .rounded_full()
            .bg(k.surface)
            .border_1()
            .border_color(k.accent)
            .shadow_md()
            .text_xs()
            .text_color(k.text)
            .child(self.text.clone())
    }
}

/// What the groups are called, in their order.
const GROUPS: [(Use, &str); 3] = [(Use::Keep, "Only with"), (Use::Hide, "Hidden"), (Use::Mark, "Marked")];

impl LogsView {
    /// The colour of a term, the same in its chip and in the lines.
    pub(super) fn hue(&self, term: usize, cx: &App) -> Hsla {
        let t = self.filter.terms.get(term);
        self.paint(term, t.and_then(|t| t.hue), t.and_then(|t| t.rgb), cx)
    }

    fn paint(&self, place: usize, hue: Option<usize>, own: Option<u32>, cx: &App) -> Hsla {
        let k = skin(cx);
        match own {
            Some(c) => rgb(c).into(),
            None => k.hues.get(hue.unwrap_or(place)).copied().unwrap_or(k.accent),
        }
    }

    fn recolor(&mut self, i: usize, hue: Option<usize>, own: Option<u32>, cx: &mut Context<Self>) {
        if let Some(t) = self.terms.get_mut(i) {
            (t.hue, t.rgb) = (hue.or(t.hue), own);
            self.refilter(cx);
        }
    }

    fn move_chip(&mut self, from: usize, before: usize, how: Use, cx: &mut Context<Self>) {
        self.landing = None;
        move_term(&mut self.terms, from, before, how);
        self.refilter(cx);
    }

    /// The ready colours in two rows.
    fn grid(me: &Entity<Self>, i: usize, cx: &App) -> Div {
        let k = skin(cx);
        let v = me.read(cx);
        let Some(t) = v.terms.get(i) else { return div() };
        let (hue, own) = (t.hue.unwrap_or(i), t.rgb);
        let pick = |me: &Entity<Self>, hue: Option<usize>, own: Option<u32>| {
            let me = me.clone();
            move |_: &ClickEvent, w: &mut Window, cx: &mut App| {
                cx.stop_propagation();
                me.update(cx, |v, cx| v.recolor(i, hue, own, cx));
                crate::float::close(w, cx);
            }
        };
        let charts = HUES.iter().enumerate().map(|(h, name)| {
            swatch(("hue", h), k.hues[h], own.is_none() && hue == h, name, cx)
                .on_click(pick(me, Some(h), None))
                .test_support()
        });
        let more = MORE.iter().enumerate().map(|(n, (c, name))| {
            swatch(("more", n), rgb(*c).into(), own == Some(*c), name, cx)
                .on_click(pick(me, None, Some(*c)))
                .test_support()
        });
        v_flex()
            .gap_1()
            .py_1()
            .child(h_flex().gap_1().children(charts))
            .child(h_flex().gap_1().children(more))
    }

    /// One thing entered to look for. A click goes to its lines, a right click offers what to do.
    fn term(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.terms[i];
        let k = skin(cx);
        let color = if t.how == Use::Hide { k.bad } else { self.hue(i, cx) };
        let set = |how: Use| {
            cx.listener(move |v: &mut Self, _: &ClickEvent, _, cx| {
                v.terms.get_mut(i).into_iter().for_each(|t| t.how = how);
                v.refilter(cx);
            })
        };
        let (sign, tip, other) = match t.how {
            Use::Keep => (IconName::Eye, "Hide these lines instead", Use::Hide),
            Use::Hide => (IconName::EyeOff, "Show only these lines instead", Use::Keep),
            Use::Mark => (IconName::Highlighter, "Show only these lines instead", Use::Keep),
        };
        let (me, term) = (cx.entity(), t.clone());
        let hidden = t.how == Use::Hide;
        let how = t.how;
        let label = Button::new(("term", i))
            .ghost()
            .xsmall()
            .label(clip_chip(&t.text))
            .tip(match (hidden, t.on) {
                (false, _) => {
                    "Go to the next line with it, with Shift to the one before. Right click to change it"
                }
                (true, true) => "Switch off. Right click to change it",
                (true, false) => "Switch on. Right click to change it",
            })
            .on_click(cx.listener(move |v, e: &ClickEvent, w, cx| {
                if hidden {
                    // Its lines are not there to go to.
                    v.terms.get_mut(i).into_iter().for_each(|t| t.on ^= true);
                    v.refilter(cx);
                } else {
                    v.jump(i, e.modifiers().shift, w, cx);
                }
            }));
        let went = self.jumped(&t.text);
        let menu = move |m: PopupMenu, w: &mut Window, cx: &mut Context<PopupMenu>| {
            let change = |label: &'static str, f: fn(&mut Term)| {
                let me = me.clone();
                PopupMenuItem::new(label).on_click(move |_, _, cx| {
                    me.update(cx, |v, cx| {
                        v.terms.get_mut(i).into_iter().for_each(f);
                        v.refilter(cx);
                    })
                })
            };
            let (edit, paint) = (me.clone(), me.clone());
            let m = m
                .item(change("Show only lines with it", |t| t.how = Use::Keep).checked(term.how == Use::Keep))
                .item(change("Hide lines with it", |t| t.how = Use::Hide).checked(term.how == Use::Hide))
                .item(change("Only highlight it", |t| t.how = Use::Mark).checked(term.how == Use::Mark))
                .separator()
                .item(change(if term.on { "Switch off" } else { "Switch on" }, |t| t.on ^= true))
                .item(
                    PopupMenuItem::new("Edit")
                        .on_click(move |_, w, cx| edit.update(cx, |v, cx| v.edit_term(i, w, cx))),
                );
            if term.how == Use::Hide {
                return m;
            }
            m.separator().submenu("Colors", w, cx, move |sub, _, _| {
                let (grid, custom) = (paint.clone(), paint.clone());
                sub.item(PopupMenuItem::element(move |_, cx| Self::grid(&grid, i, cx))).separator().item(
                    PopupMenuItem::new("Custom…").icon(icon(IconName::Palette)).on_click(move |_, w, cx| {
                        let (me, at) = (custom.clone(), w.mouse_position());
                        // The menu is still closing, and it takes what floats with it.
                        w.defer(cx, move |w, cx| {
                            let now = me.read(cx).hue(i, cx);
                            let spot = Spot { at, of: None };
                            let on =
                                move |c, cx: &mut App| me.update(cx, |v, cx| v.recolor(i, None, Some(c), cx));
                            color_card::open(spot, now, on, w, cx);
                        });
                    }),
                )
            })
        };
        let drag = DragChip { of: cx.entity_id(), at: i, text: clip_chip(&t.text).into() };
        let me = cx.entity_id();
        let line = self.landing.filter(|l| l.0 == i && cx.has_active_drag()).map(|(_, after)| {
            let bar = div().absolute().top_0().bottom_0().w(px(2.)).rounded_full().bg(k.accent);
            if after { bar.right(px(-4.)) } else { bar.left(px(-4.)) }
        });
        h_flex()
            .id(("chip", i))
            .test_support()
            .relative()
            .rounded_full()
            .border_1()
            .border_color(color.opacity(0.5))
            .bg(color.opacity(0.1))
            .when(!t.on, |d| d.opacity(0.45))
            .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
            .on_drag_move(cx.listener(move |this, e: &DragMoveEvent<DragChip>, _, cx| {
                if e.drag(cx).of != me {
                    return;
                }
                let at = e.event.position;
                let now = e.bounds.contains(&at).then(|| (i, at.x > e.bounds.center().x));
                let was = this.landing;
                if now.is_some() || was.is_some_and(|l| l.0 == i) {
                    this.landing = now;
                }
                if was != this.landing {
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(move |this, d: &DragChip, _, cx| {
                if d.of == me {
                    let after = this.landing.is_some_and(|l| l == (i, true));
                    this.move_chip(d.at, i + usize::from(after), how, cx);
                }
            }))
            .child(
                Button::new(("flip", i))
                    .ghost()
                    .xsmall()
                    .icon(icon(sign).text_color(color))
                    .accessibility_label(tip)
                    .tip(tip)
                    .on_click(set(other)),
            )
            .child(label)
            .children(went.map(|n| div().text_xs().text_color(k.muted).child(n)))
            .child(tool(("drop", i), IconName::X, "Remove").xsmall().on_click(cx.listener(
                move |this, _, _, cx| {
                    this.terms.remove(i);
                    this.refilter(cx);
                },
            )))
            .children(line)
            .context_menu(menu)
            .into_any_element()
    }

    /// What was entered, by what it does.
    pub(super) fn terms(&self, cx: &mut Context<Self>) -> Vec<Div> {
        let k = skin(cx);
        let mut out = vec![];
        for (how, name) in GROUPS {
            let all: Vec<usize> = (0..self.terms.len()).filter(|i| self.terms[*i].how == how).collect();
            if all.is_empty() {
                continue;
            }
            let color = if how == Use::Hide { k.bad } else { k.muted };
            let several = how == Use::Keep && all.iter().filter(|i| self.terms[**i].on).count() > 1;
            let chips: Vec<AnyElement> = all.into_iter().map(|i| self.term(i, cx)).collect();
            let me = cx.entity();
            let of = cx.entity_id();
            // Dropped beside the chips of a group, it goes to the end of it.
            let group = self.group(name, color, cx).on_drop(cx.listener(move |this, d: &DragChip, _, cx| {
                if d.of == of {
                    this.move_chip(d.at, this.terms.len(), how, cx);
                }
            }));
            out.push(group.children(chips).when(several, |d| {
                d.child(segmented(
                    "any",
                    [(false, "All of them".into()), (true, "Any of them".into())],
                    self.filter.any,
                    cx,
                    move |v, _, cx| {
                        me.update(cx, |this, cx| {
                            this.filter.any = v;
                            this.refilter(cx);
                        })
                    },
                ))
            }));
        }
        out
    }
}
