//! Editable key/value table with a spare row at the end, used for headers,
//! params, form fields and variables. "Bulk" switches it to plain text.

use crate::state::{settings, state};
use crate::suggest;
use crate::ui::*;
use api_er_core::history::History;
use api_er_core::store::Settings;
use api_er_core::{Id, Param, Var};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Redo, Undo};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Kv {
    pub key: String,
    pub value: String,
    pub enabled: bool,
    pub file: bool,
    pub secret: bool,
    pub note: String,
}

impl From<&Param> for Kv {
    fn from(p: &Param) -> Self {
        Kv {
            key: p.key.clone(),
            value: p.value.clone(),
            enabled: p.enabled,
            file: p.file,
            secret: false,
            note: p.note.clone(),
        }
    }
}

impl From<&Var> for Kv {
    fn from(v: &Var) -> Self {
        Kv {
            key: v.key.clone(),
            value: v.value.clone(),
            enabled: v.enabled,
            secret: v.secret,
            ..Default::default()
        }
    }
}

impl Kv {
    pub fn param(self) -> Param {
        Param { key: self.key, value: self.value, enabled: self.enabled, file: self.file, note: self.note }
    }
    pub fn var(self) -> Var {
        Var { key: self.key, value: self.value, enabled: self.enabled, secret: self.secret }
    }
}

struct Row {
    key: Entity<InputState>,
    value: Entity<InputState>,
    enabled: bool,
    file: bool,
    secret: bool,
    note: String,
    _subs: [Subscription; 2],
}

#[derive(Clone, Copy, PartialEq)]
pub enum KvKind {
    Plain,
    /// Rows can be files.
    Form,
    /// Rows can be hidden.
    Vars,
}

pub struct Changed;

/// The line between names and values, held by the table it belongs to.
struct DragNames(EntityId);

/// What is drawn under the pointer meanwhile: nothing.
struct Nothing;

impl Render for Nothing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// The checkbox's column, in rems.
const CHECK: f32 = 1.4;

pub struct KvTable {
    kind: KvKind,
    /// No button to remove a row: one that is emptied goes away by itself.
    bare: bool,
    /// The request or folder this belongs to, for suggestions. Empty for environments.
    owner: Id,
    rows: Vec<Row>,
    bulk: Option<Entity<EditorState>>,
    _bulk_sub: Option<Subscription>,
    history: History<Kv>,
    /// The rows as of the last change, to tell what the next one did.
    seen: Vec<Kv>,
    /// Takes the keyboard when the row that had it is removed, so Ctrl+Z still lands here.
    focus: FocusHandle,
    /// Saves the width of the names once a drag rests.
    save: Task<()>,
    _names: Subscription,
}

impl EventEmitter<Changed> for KvTable {}

impl KvTable {
    pub fn new(
        kind: KvKind,
        owner: &str,
        items: Vec<Kv>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let vars = kind == KvKind::Vars;
        let mut last = names(vars, cx);
        // Tables of a kind share it.
        let _names = cx.observe(&state(cx), move |_, _, cx| {
            let now = names(vars, cx);
            if std::mem::replace(&mut last, now) != now {
                cx.notify();
            }
        });
        let mut t = Self {
            kind,
            bare: false,
            owner: owner.into(),
            rows: vec![],
            bulk: None,
            _bulk_sub: None,
            history: History::default(),
            seen: items.clone(),
            focus: cx.focus_handle(),
            save: Task::ready(()),
            _names,
        };
        t.fill(items, window, cx);
        t
    }

    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }

    fn fill(&mut self, items: Vec<Kv>, window: &mut Window, cx: &mut Context<Self>) {
        self.rows = items.into_iter().map(|i| self.row(i, window, cx)).collect();
        self.pad(window, cx);
    }

    fn row(&self, i: Kv, window: &mut Window, cx: &mut Context<Self>) -> Row {
        let key = suggest::line(&i.key, "Name", &self.owner, window, cx);
        let value = suggest::line(&i.value, "Value", &self.owner, window, cx);
        if i.secret {
            value.update(cx, |v, cx| v.set_masked(true, window, cx));
        }
        let on = |this: &mut Self,
                  _: &Entity<InputState>,
                  e: &InputEvent,
                  w: &mut Window,
                  cx: &mut Context<Self>| {
            if matches!(e, InputEvent::Change) {
                this.pad(w, cx);
                this.touched(true, cx);
            }
            if this.bare && matches!(e, InputEvent::Blur) {
                this.sweep(w, cx);
            }
        };
        let _subs = [cx.subscribe_in(&key, window, on), cx.subscribe_in(&value, window, on)];
        Row { key, value, enabled: i.enabled, file: i.file, secret: i.secret, note: i.note, _subs }
    }

    /// Drop emptied rows, except the last and the one being typed in.
    fn sweep(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (before, last) = (self.rows.len(), self.rows.len().saturating_sub(1));
        let mut ix = 0;
        self.rows.retain(|r| {
            let typing = [&r.key, &r.value].iter().any(|e| e.focus_handle(cx).is_focused(window));
            ix += 1;
            ix > last || typing || !blank(r, cx)
        });
        if self.rows.len() != before {
            cx.notify();
        }
    }

    /// Always leave one blank row to type into.
    fn pad(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rows.last().is_none_or(|r| !blank(r, cx)) {
            let r = self.row(Kv { enabled: true, ..Default::default() }, window, cx);
            self.rows.push(r);
            cx.notify();
        }
    }

    pub fn items(&self, cx: &App) -> Vec<Kv> {
        self.rows
            .iter()
            .map(|r| Kv {
                key: r.key.read(cx).value().into(),
                value: r.value.read(cx).value().into(),
                enabled: r.enabled,
                file: r.file,
                secret: r.secret,
                note: r.note.clone(),
            })
            .filter(|i| !i.key.is_empty() || !i.value.is_empty())
            .collect()
    }

    /// Note a change for undo and tell the owner. `typing` joins quick ones into one step.
    fn touched(&mut self, typing: bool, cx: &mut Context<Self>) {
        let now = self.items(cx);
        self.history.record(&self.seen, &now, typing);
        self.seen = now;
        cx.emit(Changed);
        cx.notify();
    }

    fn step(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut items = self.items(cx);
        if if back { self.history.undo(&mut items) } else { self.history.redo(&mut items) } {
            self.lay(&items, window, cx);
            self.seen = items;
            cx.emit(Changed);
        }
        cx.notify();
    }

    /// Show `items`, touching only rows that differ so the caret stays where it is.
    fn lay(&mut self, items: &[Kv], window: &mut Window, cx: &mut Context<Self>) {
        for (ix, i) in items.iter().enumerate() {
            let Some(r) = self.rows.get_mut(ix) else {
                let r = self.row(i.clone(), window, cx);
                self.rows.push(r);
                continue;
            };
            for (field, new) in [(&r.key, &i.key), (&r.value, &i.value)] {
                if field.read(cx).value() != new.as_str() {
                    field.update(cx, |f, cx| f.set_value(new.clone(), window, cx));
                }
            }
            if r.secret != i.secret {
                r.value.update(cx, |v, cx| v.set_masked(i.secret, window, cx));
            }
            (r.enabled, r.file, r.secret, r.note) = (i.enabled, i.file, i.secret, i.note.clone());
        }
        self.rows.truncate(items.len());
        self.pad(window, cx);
        self.keep_focus(window, cx);
    }

    /// The focused row may just have been removed.
    fn keep_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let has = |e: &Entity<InputState>| e.focus_handle(cx).is_focused(window);
        if !self.rows.iter().any(|r| has(&r.key) || has(&r.value)) {
            self.focus.focus(window, cx);
        }
    }

    pub fn params(&self, cx: &App) -> Vec<Param> {
        self.items(cx).into_iter().map(Kv::param).collect()
    }

    /// Replace the rows without reporting a change.
    pub fn set(&mut self, items: Vec<Kv>, window: &mut Window, cx: &mut Context<Self>) {
        if self.items(cx) != items {
            self.seen = items.clone();
            self.fill(items, window, cx);
            cx.notify();
        }
    }

    fn toggle_bulk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bulk.take().is_some() {
            self._bulk_sub = None;
            cx.notify();
            return;
        }
        let text = self
            .items(cx)
            .iter()
            .map(|i| format!("{}{}: {}", if i.enabled { "" } else { "# " }, i.key, i.value))
            .collect::<Vec<_>>()
            .join("\n");
        let ed = suggest::text(&text, "text", &self.owner, window, cx);
        self._bulk_sub = Some(cx.subscribe_in(&ed, window, |this, ed, e: &InputEvent, w, cx| {
            if !matches!(e, InputEvent::Change) {
                return;
            }
            let old = this.items(cx);
            let items = ed
                .read(cx)
                .value()
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(|l| {
                    let (enabled, l) = match l.trim_start().strip_prefix("# ") {
                        Some(l) => (false, l),
                        None => (true, l),
                    };
                    let (k, v) = l.split_once(':').unwrap_or((l, ""));
                    // Flags that text cannot show carry over by name.
                    let prev = old.iter().find(|o| o.key == k.trim());
                    Kv {
                        key: k.trim().into(),
                        value: v.trim_start().into(),
                        enabled,
                        file: prev.is_some_and(|p| p.file),
                        secret: prev.is_some_and(|p| p.secret),
                        note: prev.map(|p| p.note.clone()).unwrap_or_default(),
                    }
                })
                .collect();
            this.fill(items, w, cx);
            this.touched(true, cx);
        }));
        self.bulk = Some(ed);
        cx.notify();
    }

    fn size_names(&mut self, to: f32, cx: &mut Context<Self>) {
        let vars = self.kind == KvKind::Vars;
        state(cx).update(cx, |s, cx| s.size_names(vars, to, cx));
        self.save = cx.spawn(async move |_, cx| {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            cx.update(|cx| state(cx).update(cx, |s, cx| s.save_settings(cx)));
        });
    }

    /// Between names and values, to drag. Rows touch, so it looks like one line.
    fn handle(&self, ix: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let k = skin(cx);
        div()
            .id(("names", ix))
            .test_support()
            .absolute()
            .top(px(-2.))
            .bottom(px(-3.))
            .right(px(-5.))
            .w(px(9.))
            .flex()
            .justify_center()
            .occlude()
            .cursor_col_resize()
            .child(div().w(px(1.)).h_full().group_hover("table", |d| d.bg(k.border)))
            .hover(|d| d.bg(k.accent.opacity(0.25)))
            .on_drag(DragNames(cx.entity_id()), |_, _, _, cx| cx.new(|_| Nothing))
            .on_click(cx.listener(|this, e: &ClickEvent, _, cx| {
                if e.click_count() == 2 {
                    this.size_names(Settings::NAMES, cx)
                }
            }))
    }

    fn pick_file(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.rows[ix].value.clone();
        pick(PickWhat::Files, window, cx, move |paths, w, cx| {
            if let Some(p) = paths.first() {
                let p = p.display().to_string();
                value.update(cx, |v, cx| v.replace_all(p, w, cx));
            }
        });
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum PickWhat {
    Files,
    Folder,
}

/// Native file or folder picker.
pub fn pick(
    what: PickWhat,
    window: &mut Window,
    cx: &mut App,
    on: impl FnOnce(Vec<std::path::PathBuf>, &mut Window, &mut App) + 'static,
) {
    let rx = cx.prompt_for_paths(PathPromptOptions {
        files: what == PickWhat::Files,
        directories: what == PickWhat::Folder,
        multiple: what == PickWhat::Files,
        prompt: None,
    });
    window
        .spawn(cx, async move |cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = cx.update(|w, cx| on(paths, w, cx));
            }
        })
        .detach();
}

fn blank(r: &Row, cx: &App) -> bool {
    r.key.read(cx).text().len() == 0 && r.value.read(cx).text().len() == 0
}

fn names(vars: bool, cx: &App) -> f32 {
    let s = settings(cx);
    if vars { s.vars_names } else { s.pair_names }
}

impl Render for KvTable {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let bulk = self.bulk.is_some();
        let switch = Button::new("bulk")
            .ghost()
            .xsmall()
            .label(if bulk { "Table" } else { "Bulk edit" })
            .on_click(cx.listener(|this, _, w, cx| this.toggle_bulk(w, cx)));
        if let Some(ed) = &self.bulk {
            return v_flex()
                .size_full()
                .gap_1()
                .child(h_flex().justify_end().child(switch))
                .child(div().flex_1().min_h(rems(8.)).child(suggest::code(ed, cx)))
                .into_any_element();
        }
        let (undo, redo) = (self.history.can_undo(), self.history.can_redo());
        let last = self.rows.len().saturating_sub(1);
        let kind = self.kind;
        let eyes = settings(cx).secret_buttons;
        let names = names(kind == KvKind::Vars, cx);
        let handles: Vec<_> = (0..self.rows.len()).map(|ix| self.handle(ix, cx).into_any_element()).collect();
        v_flex()
            .w_full()
            .group("table")
            .on_drag_move(cx.listener(|this, e: &DragMoveEvent<DragNames>, w, cx| {
                if e.drag(cx).0 != cx.entity_id() {
                    return;
                }
                // Names start after the checkbox and a gap.
                let from = e.bounds.left() + w.rem_size() * (CHECK + 0.25);
                this.size_names((e.event.position.x - from) / e.bounds.size.width, cx);
            }))
            .key_context("KvTable")
            .track_focus(&self.focus)
            // Before a field's own undo, which knows nothing of the other rows.
            .capture_action(cx.listener(|this, _: &Undo, w, cx| {
                cx.stop_propagation();
                this.step(true, w, cx)
            }))
            .capture_action(cx.listener(|this, _: &Redo, w, cx| {
                cx.stop_propagation();
                this.step(false, w, cx)
            }))
            .child(
                h_flex()
                    .justify_end()
                    .pb_1()
                    .when(undo || redo, |d| {
                        d.child(
                            tool("undo", IconName::Undo2, "Undo, Ctrl+Z")
                                .xsmall()
                                .disabled(!undo)
                                .on_click(cx.listener(|this, _, w, cx| this.step(true, w, cx))),
                        )
                        .child(
                            tool("redo", IconName::Redo2, "Redo, Ctrl+Y")
                                .xsmall()
                                .disabled(!redo)
                                .on_click(cx.listener(|this, _, w, cx| this.step(false, w, cx))),
                        )
                    })
                    .child(switch),
            )
            .children(self.rows.iter().zip(handles).enumerate().map(|(ix, (r, handle))| {
                let spare = ix == last;
                h_flex()
                    .id(("row", ix))
                    .group("kv")
                    .w_full()
                    .gap_1()
                    .py_0p5()
                    .border_b_1()
                    .border_color(k.border.opacity(0.5))
                    .when(!r.enabled, |d| d.opacity(0.5))
                    .child(div().w(rems(CHECK)).flex_none().when(!spare, |d| {
                        d.child(Checkbox::new(("on", ix)).checked(r.enabled).small().on_click(cx.listener(
                            move |this, on: &bool, _, cx| {
                                this.rows[ix].enabled = *on;
                                this.touched(false, cx);
                            },
                        )))
                    }))
                    .child(
                        div()
                            .relative()
                            .w(relative(names))
                            .flex_none()
                            .font_family(CODE_FONT)
                            .child(suggest::field(&r.key, Input::new(&r.key).small().appearance(false), cx))
                            .child(handle),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .font_family(CODE_FONT)
                            .child(suggest::field(
                                &r.value,
                                Input::new(&r.value).small().appearance(false),
                                cx,
                            ))
                            // Over the end of the value, so it takes no room until it is needed.
                            .when(!spare && !self.bare, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .right_0()
                                        .top_0()
                                        .bottom_0()
                                        .flex()
                                        .items_center()
                                        .invisible()
                                        .group_hover("kv", |d| d.visible())
                                        .child(div().rounded(px(6.)).bg(k.raised).child(
                                            tool(("del", ix), IconName::X, "Remove").on_click(cx.listener(
                                                move |this, _, w, cx| {
                                                    this.rows.remove(ix);
                                                    this.pad(w, cx);
                                                    this.keep_focus(w, cx);
                                                    this.touched(false, cx);
                                                },
                                            )),
                                        )),
                                )
                            }),
                    )
                    .when(kind == KvKind::Form && r.file, |d| {
                        d.child(
                            tool(("pick", ix), IconName::FolderOpen, "Choose file")
                                .on_click(cx.listener(move |this, _, w, cx| this.pick_file(ix, w, cx))),
                        )
                    })
                    .when(kind == KvKind::Form, |d| {
                        d.child(tool(("file", ix), IconName::File, "Send a file").selected(r.file).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.rows[ix].file ^= true;
                                this.touched(false, cx);
                            }),
                        ))
                    })
                    .when(kind == KvKind::Vars && (eyes || r.secret), |d| {
                        let (i, tip) = if r.secret {
                            (IconName::EyeOff, "Secret: hidden and left out of exports")
                        } else {
                            (IconName::Eye, "Make this a secret")
                        };
                        d.child(tool(("secret", ix), i, tip).on_click(cx.listener(move |this, _, w, cx| {
                            let r = &mut this.rows[ix];
                            r.secret ^= true;
                            let s = r.secret;
                            r.value.update(cx, |v, cx| v.set_masked(s, w, cx));
                            this.touched(false, cx);
                        })))
                    })
            }))
            .into_any_element()
    }
}
