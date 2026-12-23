//! Tabs for things that are not requests: folder settings, environments, globals.
//! Both save by themselves shortly after the last change.

use crate::auth::AuthEditor;
use crate::kv::{Changed, Kv, KvKind, KvTable};
use crate::request_view::scroll;
use crate::state::{Go, settings, state};
use crate::suggest;
use crate::ui::*;
use crate::zoom::zooms;
use api_er_core::{Environment, Folder, Id, Var};
use gpui_kit::component::v_resizable;

const SETTLE: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, PartialEq)]
enum Section {
    Variables,
    Auth,
    Scripts,
    Docs,
}

pub struct FolderView {
    pub id: Id,
    root: bool,
    section: Section,
    show_post: bool,
    vars: Entity<KvTable>,
    auth: Entity<AuthEditor>,
    pre: Entity<EditorState>,
    post: Entity<EditorState>,
    docs: Entity<EditorState>,
    pending: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl FolderView {
    pub fn new(id: Id, window: &mut Window, cx: &mut Context<Self>) -> Option<Self> {
        let mut c = state(cx).read(cx).collection_of(&id)?.clone();
        let root = c.root.id == id;
        let f: Folder = c.folder_mut(&id)?.clone();
        let vars = c.vars.iter().map(Kv::from).collect();
        let vars = cx.new(|cx| KvTable::new(KvKind::Vars, &id, vars, window, cx));
        let auth = cx.new(|cx| AuthEditor::new(&f.auth, !root, &id, window, cx));
        let pre = suggest::script(&f.scripts.pre, &id, window, cx);
        let post = suggest::script(&f.scripts.post, &id, window, cx);
        let docs = editor(&f.docs, "markdown", window, cx);
        let mut _subs = vec![
            cx.subscribe(&vars, |this, _, _: &Changed, cx| this.touched(cx)),
            cx.subscribe(&auth, |this, _, _: &Changed, cx| this.touched(cx)),
            cx.observe_in(&state(cx), window, |this, _, w, cx| this.sync(w, cx)),
        ];
        for e in [&pre, &post, &docs] {
            _subs.push(cx.subscribe(e, |this, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    this.touched(cx);
                }
            }));
        }
        let scripted = !f.scripts.is_empty();
        let section = match (root, scripted) {
            (true, _) => Section::Variables,
            (_, true) => Section::Scripts,
            _ => Section::Auth,
        };
        let show_post = scripted && f.scripts.pre.trim().is_empty();
        Some(Self { id, root, section, show_post, vars, auth, pre, post, docs, pending: None, _subs })
    }

    pub fn title(&self, cx: &App) -> String {
        let st = state(cx);
        let c = st.read(cx).collection_of(&self.id).cloned();
        c.and_then(|mut c| c.folder_mut(&self.id).map(|f| f.name.clone())).unwrap_or("Deleted".into())
    }

    fn touched(&mut self, cx: &mut Context<Self>) {
        self.pending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let _ = this.update(cx, |this, cx| this.flush(cx));
        }));
    }

    pub fn flush(&mut self, cx: &mut Context<Self>) {
        if self.pending.take().is_none() {
            return;
        }
        let vars: Vec<Var> = self.vars.read(cx).items(cx).into_iter().map(Kv::var).collect();
        let auth = self.auth.read(cx).value(cx);
        let text = |e: &Entity<EditorState>, cx: &App| e.read(cx).value().to_string();
        let (pre, post, docs) = (text(&self.pre, cx), text(&self.post, cx), text(&self.docs, cx));
        let (id, root) = (self.id.clone(), self.root);
        state(cx).update(cx, |s, cx| {
            s.edit_collection(&id, cx, |c| {
                if root {
                    c.vars = vars;
                }
                if let Some(f) = c.folder_mut(&id) {
                    (f.auth, f.docs) = (auth, docs);
                    (f.scripts.pre, f.scripts.post) = (pre, post);
                }
            })
        });
    }

    /// Scripts can change collection variables while this tab is open.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.root && self.pending.is_none() {
            let now: Option<Vec<Kv>> =
                state(cx).read(cx).collection_of(&self.id).map(|c| c.vars.iter().map(Kv::from).collect());
            if let Some(now) = now.filter(|n| *n != self.vars.read(cx).items(cx)) {
                self.vars.update(cx, |v, cx| v.set(now, window, cx));
                self.pending = None;
            }
        }
        cx.notify();
    }
}

impl Render for FolderView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let tools = settings(cx).tools;
        let mut sections: Vec<(Section, SharedString)> = vec![];
        if self.root {
            sections.push((Section::Variables, "Variables".into()));
        }
        sections.push((Section::Auth, "Auth".into()));
        // Scripts that run are never hidden, whatever the mode.
        let has = |e: &Entity<EditorState>| !e.read(cx).value().trim().is_empty();
        if tools.scripts || has(&self.pre) || has(&self.post) {
            sections.push((Section::Scripts, "Scripts".into()));
        }
        sections.push((Section::Docs, "Docs".into()));
        let this = cx.entity();
        let t = this.clone();
        let id = self.id.clone();
        let content = match self.section {
            Section::Variables => scroll("vars", self.vars.clone()).into_any_element(),
            Section::Auth => scroll("auth", self.auth.clone()).into_any_element(),
            Section::Docs => {
                zooms(div().size_full().child(area(&self.docs).h(relative(1.))), cx).into_any_element()
            }
            Section::Scripts => v_flex()
                .size_full()
                .gap_2()
                .child(h_flex().child(segmented(
                    "when",
                    [(false, "Before request".into()), (true, "After response".into())],
                    self.show_post,
                    cx,
                    move |v, _, cx| {
                        t.update(cx, |t, cx| {
                            t.show_post = v;
                            cx.notify();
                        })
                    },
                )))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(suggest::code(if self.show_post { &self.post } else { &self.pre }, cx)),
                )
                .into_any_element(),
        };
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        icon(if self.root { IconName::Library } else { IconName::Folder })
                            .large()
                            .text_color(k.accent),
                    )
                    .child(div().flex_1().text_xl().font_weight(FontWeight::BOLD).child(self.title(cx)))
                    .when(tools.runner, |d| {
                        d.child(
                            Button::new("run")
                                .primary()
                                .icon(icon(IconName::Play))
                                .label("Run all")
                                .on_click(move |_, _, cx| {
                                    let id = id.clone();
                                    state(cx).update(cx, |s, cx| s.go(Go::Runner(Some(id)), cx))
                                }),
                        )
                    }),
            )
            .child(h_flex().child(segmented("section", sections, self.section, cx, move |v, _, cx| {
                this.update(cx, |t, cx| {
                    t.section = v;
                    cx.notify();
                })
            })))
            .child(div().text_sm().text_color(k.muted).child(match self.section {
                Section::Variables => "Use them anywhere in this collection as {{name}}.",
                Section::Auth => "Used by every request inside that inherits its auth.",
                Section::Scripts => "Runs for every request inside.",
                Section::Docs => "Notes for whoever opens this next.",
            }))
            .child(div().flex_1().min_h_0().child(reveal(
                ("part", self.section as usize),
                div().size_full().child(content),
                cx,
            )))
    }
}

/// An environment, or the globals when `id` is `None`.
pub struct EnvView {
    pub id: Option<Id>,
    /// Drawn small, for the variables pane.
    pane: bool,
    vars: Entity<KvTable>,
    pending: Option<Task<()>>,
    _subs: [Subscription; 2],
}

impl EnvView {
    pub fn new(id: Option<Id>, pane: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let items = Self::stored(&id, cx).unwrap_or_default();
        let vars = cx.new(|cx| {
            let t = KvTable::new(KvKind::Vars, "", items, window, cx);
            // The pane is narrow: values need all of it.
            if pane { t.bare() } else { t }
        });
        let _subs = [
            cx.subscribe(&vars, |this, _, _: &Changed, cx| {
                this.pending = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SETTLE).await;
                    let _ = this.update(cx, |this, cx| this.flush(cx));
                }));
            }),
            cx.observe_in(&state(cx), window, |this, _, w, cx| {
                if this.pending.is_none()
                    && let Some(now) =
                        Self::stored(&this.id, cx).filter(|n| *n != this.vars.read(cx).items(cx))
                {
                    this.vars.update(cx, |v, cx| v.set(now, w, cx));
                    this.pending = None;
                }
                cx.notify();
            }),
        ];
        Self { id, pane, vars, pending: None, _subs }
    }

    fn stored(id: &Option<Id>, cx: &App) -> Option<Vec<Kv>> {
        let st = state(cx);
        let s = st.read(cx);
        let v = match id {
            None => &s.globals,
            Some(id) => &s.environments.iter().find(|e| e.id == *id)?.vars,
        };
        Some(v.iter().map(Kv::from).collect())
    }

    pub fn title(&self, cx: &App) -> String {
        let Some(id) = &self.id else { return "Globals".into() };
        let st = state(cx);
        let s = st.read(cx);
        s.environments.iter().find(|e| e.id == *id).map_or("Deleted".into(), |e| e.name.clone())
    }

    pub fn flush(&mut self, cx: &mut Context<Self>) {
        if self.pending.take().is_none() {
            return;
        }
        let vars: Vec<Var> = self.vars.read(cx).items(cx).into_iter().map(Kv::var).collect();
        let id = self.id.clone();
        state(cx).update(cx, |s, cx| match id {
            None => s.save_globals(vars, cx),
            Some(id) => {
                if let Some(e) = s.environments.iter().find(|e| e.id == id).cloned() {
                    s.save_environment(Environment { vars, ..e }, cx);
                }
            }
        });
    }
}

impl Render for EnvView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let picture = if self.id.is_none() { IconName::Globe } else { IconName::Layers };
        if self.pane {
            let go = self.id.clone().map_or(Go::Globals, Go::Environment);
            let name = div()
                .id("open")
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .underline()
                .cursor_pointer()
                .hover(|d| d.text_color(k.accent))
                .tip("Open in a tab")
                .on_click(move |_, _, cx| state(cx).update(cx, |s, cx| s.go(go.clone(), cx)))
                .test_support();
            return v_flex()
                .size_full()
                .child(
                    h_flex()
                        .gap_2()
                        .child(icon(picture).small().text_color(k.accent))
                        .child(name.child(self.title(cx))),
                )
                .child(scroll("vars", self.vars.clone()));
        }
        let active = self.id.is_some() && settings(cx).active_env == self.id;
        let id = self.id.clone();
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .child(
                h_flex()
                    .gap_3()
                    .child(icon(picture).large().text_color(k.accent))
                    .child(div().flex_1().text_xl().font_weight(FontWeight::BOLD).child(self.title(cx)))
                    .when(self.id.is_some() && !active, |d| {
                        d.child(Button::new("use").primary().label("Use this").on_click(move |_, _, cx| {
                            let id = id.clone();
                            state(cx).update(cx, |s, cx| s.edit_settings(cx, |s| s.active_env = id))
                        }))
                    })
                    .when(active, |d| {
                        d.child(
                            h_flex()
                                .gap_1()
                                .text_sm()
                                .text_color(k.good)
                                .child(icon(IconName::CircleCheck).small())
                                .child("In use"),
                        )
                    }),
            )
            .child(div().text_sm().text_color(k.muted).child(if self.id.is_none() {
                "Available everywhere as {{name}}. An environment with the same name wins."
            } else if settings(cx).secret_buttons {
                "Write {{name}} in a URL, header or body. The eye hides a value."
            } else {
                "Write {{name}} in a URL, header or body."
            }))
            .child(scroll("vars", self.vars.clone()))
    }
}

/// The pane on the right: the environment in use above the globals, both editable.
pub struct VarsPane {
    env: Option<Entity<EnvView>>,
    globals: Entity<EnvView>,
    _sub: Subscription,
}

impl VarsPane {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let globals = cx.new(|cx| EnvView::new(None, true, window, cx));
        let _sub = cx.observe_in(&state(cx), window, |this, _, w, cx| this.follow(w, cx));
        let mut this = Self { env: None, globals, _sub };
        this.follow(window, cx);
        this
    }

    /// Show whichever environment is in use now.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let want = state(cx).read(cx).active_env().map(|e| e.id.clone());
        if self.env.as_ref().and_then(|e| e.read(cx).id.clone()) == want {
            return;
        }
        if let Some(old) = self.env.take() {
            old.update(cx, |v, cx| v.flush(cx));
        }
        self.env = want.map(|id| cx.new(|cx| EnvView::new(Some(id), true, window, cx)));
        cx.notify();
    }

    /// Save what was typed a moment ago.
    pub fn flush(&self, cx: &mut App) {
        for v in self.env.iter().chain([&self.globals]) {
            v.update(cx, |v, cx| v.flush(cx));
        }
    }
}

impl Render for VarsPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let used = self.env.as_ref().map_or(0, |v| v.entity_id().as_u64());
        let env = match &self.env {
            Some(v) => v.clone().into_any_element(),
            None => empty(IconName::Layers, "Pick an environment at the top right", cx).into_any_element(),
        };
        v_flex()
            .size_full()
            .p_3()
            .gap_3()
            .rounded(px(12.))
            .bg(k.glass)
            .overflow_hidden()
            .child(h_flex().child(div().flex_1().text_sm().text_color(k.muted).child("Variables")).child(
                tool("close", IconName::X, "Close, Ctrl+E").on_click(|_, _, cx| {
                    state(cx).update(cx, |s, cx| s.edit_settings(cx, |s| s.vars_open = false))
                }),
            ))
            .child(div().flex_1().min_h_0().child(split(
                v_resizable("vars-split"),
                "vars",
                |a, b| {
                    let env = reveal(("env", used), div().size_full().pb_2().child(env), cx);
                    let globals = div().size_full().pt_3().child(self.globals.clone());
                    let range = px(110.)..Pixels::MAX;
                    [a.size_range(range.clone()).child(env), b.size_range(range).child(globals)]
                },
                cx,
            )))
    }
}
