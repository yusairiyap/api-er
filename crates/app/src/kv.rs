//! Editable key/value table with a spare row at the end, used for headers,
//! params, form fields and variables. "Bulk" switches it to plain text.

use crate::state::settings;
use crate::suggest;
use crate::ui::*;
use api_er_core::{Id, Param, Var};
use gpui_kit::component::checkbox::Checkbox;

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

pub struct KvTable {
    kind: KvKind,
    /// The request or folder this belongs to, for suggestions. Empty for environments.
    owner: Id,
    rows: Vec<Row>,
    bulk: Option<Entity<EditorState>>,
    _bulk_sub: Option<Subscription>,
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
        let mut t = Self { kind, owner: owner.into(), rows: vec![], bulk: None, _bulk_sub: None };
        t.fill(items, window, cx);
        t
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
                cx.emit(Changed);
            }
        };
        let _subs = [cx.subscribe_in(&key, window, on), cx.subscribe_in(&value, window, on)];
        Row { key, value, enabled: i.enabled, file: i.file, secret: i.secret, note: i.note, _subs }
    }

    /// Always leave one blank row to type into.
    fn pad(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let blank =
            |r: &Row, cx: &App| r.key.read(cx).text().len() == 0 && r.value.read(cx).text().len() == 0;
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

    pub fn params(&self, cx: &App) -> Vec<Param> {
        self.items(cx).into_iter().map(Kv::param).collect()
    }

    /// Replace the rows without reporting a change.
    pub fn set(&mut self, items: Vec<Kv>, window: &mut Window, cx: &mut Context<Self>) {
        if self.items(cx) != items {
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
            cx.emit(Changed);
        }));
        self.bulk = Some(ed);
        cx.notify();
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
        let last = self.rows.len().saturating_sub(1);
        let kind = self.kind;
        let eyes = settings(cx).secret_buttons;
        v_flex()
            .w_full()
            .child(h_flex().justify_end().pb_1().child(switch))
            .children(self.rows.iter().enumerate().map(|(ix, r)| {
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
                    .child(div().w(rems(1.4)).flex_none().when(!spare, |d| {
                        d.child(Checkbox::new(("on", ix)).checked(r.enabled).small().on_click(cx.listener(
                            move |this, on: &bool, _, cx| {
                                this.rows[ix].enabled = *on;
                                cx.emit(Changed);
                                cx.notify();
                            },
                        )))
                    }))
                    .child(div().w(relative(0.34)).flex_none().font_family(CODE_FONT).child(suggest::field(
                        &r.key,
                        Input::new(&r.key).small().appearance(false),
                        cx,
                    )))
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
                            .when(!spare, |d| {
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
                                                    cx.emit(Changed);
                                                    cx.notify();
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
                                cx.emit(Changed);
                                cx.notify();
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
                            cx.emit(Changed);
                            cx.notify();
                        })))
                    })
            }))
            .into_any_element()
    }
}
