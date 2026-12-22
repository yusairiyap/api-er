//! "Where should this request live?"

use crate::request_view::RequestView;
use crate::state::state;
use crate::ui::*;
use api_er_core::{Collection, Folder, Id, Item};
use gpui_kit::component::dialog::{DialogAction, DialogFooter};

struct Picker {
    name: Entity<InputState>,
    parent: Option<Id>,
}

fn folders(f: &Folder, depth: usize, out: &mut Vec<(Id, String, usize)>) {
    out.push((f.id.clone(), f.name.clone(), depth));
    for i in &f.items {
        if let Item::Folder(c) = i {
            folders(c, depth + 1, out);
        }
    }
}

pub fn open(view: Entity<RequestView>, window: &mut Window, cx: &mut App) {
    // The view is being updated right now, so read it on the next turn.
    window.defer(cx, move |window, cx| {
        let name = view.read(cx).req.name.clone();
        let name = input(&name, "Name", window, cx);
        name.update(cx, |n, cx| n.select_all(window, cx));
        let st = state(cx);
        if st.read(cx).collections.is_empty() {
            st.update(cx, |s, cx| s.add_collection(Collection::new("My collection"), cx));
        }
        let parent = st.read(cx).collections.first().map(|c| c.root.id.clone());
        let picker = cx.new(|_| Picker { name, parent });
        let first = std::cell::Cell::new(true);
        window.open_dialog(cx, move |d, w, cx| {
            if first.replace(false) {
                picker.read(cx).name.focus_handle(cx).focus(w, cx);
            }
            let (p, v) = (picker.clone(), view.clone());
            d.title("Save request")
                .w(px(460.))
                .child(picker.clone())
                .footer(
                    DialogFooter::new()
                        .child(DialogAction::new().child(Button::new("ok").primary().label("Save"))),
                )
                .on_ok(move |_, _, cx| {
                    let p = p.read(cx);
                    let name = p.name.read(cx).value().trim().to_owned();
                    let (false, Some(parent)) = (name.is_empty(), p.parent.clone()) else {
                        return false;
                    };
                    v.update(cx, |v, cx| v.save_to(&parent, name, cx));
                    true
                })
        });
    });
}

impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let mut rows = vec![];
        for c in &state(cx).read(cx).collections {
            folders(&c.root, 0, &mut rows);
        }
        v_flex().gap_3().child(Input::new(&self.name)).child(
            v_flex()
                .id("folders")
                .h(rems(16.))
                .overflow_y_scroll()
                .rounded(px(8.))
                .border_1()
                .border_color(k.border)
                .p_1()
                .children(rows.into_iter().enumerate().map(|(ix, (id, name, depth))| {
                    let on = self.parent.as_ref() == Some(&id);
                    h_flex()
                        .id(ix)
                        .gap_2()
                        .py_1()
                        .pl(rems(0.5 + depth as f32))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .text_sm()
                        .map(|d| if on { d.bg(k.accent.opacity(0.18)) } else { d.hover(|d| d.bg(k.raised)) })
                        .child(
                            icon(if depth == 0 { IconName::Library } else { IconName::Folder })
                                .small()
                                .text_color(if on { k.accent } else { k.muted }),
                        )
                        .child(name)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.parent = Some(id.clone());
                            cx.notify();
                        }))
                })),
        )
    }
}
