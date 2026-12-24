//! The window: title bar, rail, sidebar, panes of tabs, console and status bar.

use crate::console::Console;
use crate::cookies_view::CookiesView;
use crate::details::{EnvView, FolderView, VarsPane};
use crate::jump::{Closed, Jump, flip_look};
use crate::logs_view::{LOGS_TAB, LogsView, SourcesChanged};
use crate::mood::{Mood, mood, wordmark};
use crate::request_view::{DraftChanged, RequestView};
use crate::runner_view::{Arranged, RunnerView};
use crate::settings_view::{SettingsView, edit};
use crate::sidebar::{DragItem, Side, Sidebar};
use crate::state::{Go, settings, state};
use crate::transfer;
use crate::ui::*;
use crate::wizard::{Finished, Wizard};
use api_er_core::store::{GroupState, LogSet, Page, PaneState, Session, Splits, TabState};
use api_er_core::{Id, Request, update};
use gpui_kit::component::input::{Redo, Undo};
use gpui_kit::component::{TitleBar, h_resizable, v_resizable};

actions!(
    api_er,
    [
        Send,
        Save,
        NewTab,
        NewTelnet,
        CloseTab,
        ReopenTab,
        NextTab,
        PreviousTab,
        SplitRight,
        SplitDown,
        JumpTo,
        ToggleSidebar,
        ToggleVariables,
        ToggleConsole,
        OpenSettings,
        ImportFiles,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        FlipLook,
    ]
);

pub fn bind_keys(cx: &mut App) {
    // Bound a second time inside inputs, which claim some of these for text editing.
    for ctx in ["Shell", "Shell > Input"] {
        let c = Some(ctx);
        let table = Some("KvTable");
        cx.bind_keys([
            KeyBinding::new("ctrl-z", Undo, table),
            KeyBinding::new("ctrl-y", Redo, table),
            KeyBinding::new("ctrl-shift-z", Redo, table),
            KeyBinding::new("ctrl-enter", Send, c),
            KeyBinding::new("ctrl-s", Save, c),
            KeyBinding::new("ctrl-t", NewTab, c),
            KeyBinding::new("ctrl-w", CloseTab, c),
            KeyBinding::new("ctrl-shift-t", ReopenTab, c),
            KeyBinding::new("ctrl-tab", NextTab, c),
            KeyBinding::new("ctrl-shift-tab", PreviousTab, c),
            KeyBinding::new("ctrl-\\", SplitRight, c),
            KeyBinding::new("ctrl-k", JumpTo, c),
            KeyBinding::new("ctrl-b", ToggleSidebar, c),
            KeyBinding::new("ctrl-e", ToggleVariables, c),
            KeyBinding::new("ctrl-`", ToggleConsole, c),
            KeyBinding::new("ctrl-,", OpenSettings, c),
            KeyBinding::new("ctrl-o", ImportFiles, c),
            KeyBinding::new("ctrl-=", ZoomIn, c),
            KeyBinding::new("ctrl-+", ZoomIn, c),
            KeyBinding::new("ctrl--", ZoomOut, c),
            KeyBinding::new("ctrl-0", ZoomReset, c),
            KeyBinding::new("ctrl-shift-l", FlipLook, c),
        ]);
    }
    // Also in dialogs, which are not in the shell.
    cx.bind_keys([
        KeyBinding::new("ctrl-=", ZoomIn, None),
        KeyBinding::new("ctrl-+", ZoomIn, None),
        KeyBinding::new("ctrl--", ZoomOut, None),
        KeyBinding::new("ctrl-0", ZoomReset, None),
    ]);
}

const MAX_PANES: usize = 4;
/// In place of the number of a tab: the room beside them.
const ROOM: usize = usize::MAX;
/// Height of the title bar in rems.
const TITLE_HEIGHT: f32 = 2.7;
/// Space around each card, in pixels.
pub const GUTTER: f32 = 3.;

#[derive(Clone)]
enum Content {
    Request(Entity<RequestView>),
    Folder(Entity<FolderView>),
    Env(Entity<EnvView>),
    Runner(Entity<RunnerView>),
    Logs(Entity<LogsView>),
    Cookies(Entity<CookiesView>),
    Settings(Entity<SettingsView>),
}

struct Tab {
    id: usize,
    content: Content,
    pinned: bool,
    /// The group in its pane that it belongs to. Pinned tabs have none.
    group: Option<usize>,
    _subs: Vec<Subscription>,
}

/// Tabs that belong together: side by side, under one name and colour.
struct Group {
    id: usize,
    name: String,
    hue: usize,
    /// Only the name shows, and the tab in front.
    folded: bool,
}

struct Pane {
    id: usize,
    column: usize,
    tabs: Vec<Tab>,
    groups: Vec<Group>,
    active: usize,
    scroll: ScrollHandle,
    /// The tab last scrolled into view.
    seen: std::cell::Cell<usize>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Zone {
    Middle,
    Right,
    Down,
}

impl Zone {
    /// The part of a pane the pointer is over.
    fn at(p: Point<Pixels>, b: Bounds<Pixels>) -> Self {
        if (p.x - b.left()) / b.size.width > 0.7 {
            Self::Right
        } else if (p.y - b.top()) / b.size.height > 0.7 {
            Self::Down
        } else {
            Self::Middle
        }
    }
}

/// Where a drop on `pane` ends up, as x, y, width and height in shares of the work
/// area. `cells` are the panes as (id, column) in order. `gone` is the pane that the
/// drop empties. Panes share the space evenly after every change of layout.
fn landing(cells: &[(usize, usize)], gone: Option<usize>, pane: usize, zone: Zone) -> [f32; 4] {
    let left: Vec<_> = cells.iter().filter(|c| Some(c.0) != gone).collect();
    let column = left.iter().find(|c| c.0 == pane).map_or(0, |c| c.1);
    let mut columns: Vec<usize> = left.iter().map(|c| c.1).collect();
    columns.dedup();
    let rows: Vec<usize> = left.iter().filter(|c| c.1 == column).map(|c| c.0).collect();
    let (mut x, mut w) = (columns.iter().position(|c| *c == column).unwrap_or(0), columns.len().max(1));
    let (mut y, mut h) = (rows.iter().position(|r| *r == pane).unwrap_or(0), rows.len().max(1));
    match zone {
        Zone::Middle => {}
        Zone::Right => (x, w, y, h) = (x + 1, w + 1, 0, 1),
        Zone::Down => (y, h) = (y + 1, h + 1),
    }
    [x as f32 / w as f32, y as f32 / h as f32, 1. / w as f32, 1. / h as f32]
}

/// What a drop right now would do.
#[derive(Clone, Copy, PartialEq)]
struct Hint {
    pane: usize,
    zone: Zone,
    /// The pane that loses its last tab, and so closes.
    gone: Option<usize>,
}

/// Where among the tabs of a pane a drop goes.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Spot {
    Last,
    Before(usize),
    After(usize),
    /// Into one group with this tab.
    With(usize),
    /// Into this group, at its end.
    Join(usize),
    /// In front of this group.
    Ahead(usize),
}

impl Spot {
    /// The tab or group under the pointer. Their ids come from one count.
    fn over(self) -> Option<usize> {
        match self {
            Self::Last => None,
            Self::Before(i) | Self::After(i) | Self::With(i) | Self::Join(i) | Self::Ahead(i) => Some(i),
        }
    }

    /// Over a tab: its ends put the drop beside it, its middle stacks the two.
    fn on_tab(id: usize, pinned: bool, p: Point<Pixels>, b: Bounds<Pixels>) -> Self {
        let edge = if pinned { 0.5 } else { 0.28 };
        match (p.x - b.left()) / b.size.width {
            x if x < edge => Self::Before(id),
            x if x > 1. - edge => Self::After(id),
            _ => Self::With(id),
        }
    }
}

/// A tab in the air.
#[derive(Clone)]
struct DragTab {
    id: usize,
    name: SharedString,
}

impl Render for DragTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        div()
            .px_3()
            .py_1p5()
            .rounded(px(8.))
            .bg(k.accent)
            .text_color(k.on_accent)
            .text_sm()
            .child(self.name.clone())
    }
}

pub struct Shell {
    focus: FocusHandle,
    sidebar: Entity<Sidebar>,
    console: Option<Entity<Console>>,
    vars: Option<Entity<VarsPane>>,
    wizard: Option<Entity<Wizard>>,
    jump: Option<(Entity<Jump>, Subscription)>,
    /// The one just closed, while it fades.
    jumped: Option<Entity<Jump>>,
    usage: Option<Entity<crate::usage::Usage>>,
    flow: Entity<crate::usage::Flow>,
    panes: Vec<Pane>,
    /// Index of the pane that last had attention.
    at: usize,
    /// The pane under a dragged tab, and which part of it.
    hint: Option<Hint>,
    /// The place among the tabs a dragged one would take.
    spot: Option<Spot>,
    /// The tab clicked last, so a double click means one tab and not two.
    clicked: Option<usize>,
    /// The section picked last in a request.
    section: Option<String>,
    next_id: usize,
    closed: Vec<TabState>,
    /// How the panes share the space, and the layout that is for. Empty: evenly.
    splits: Splits,
    layout: String,
    autosave: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl Shell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let st = state(cx);
        let session: Session = st.read(cx).store.load("session");
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let _subs = vec![
            cx.subscribe_in(&st, window, |this, _, g: &Go, w, cx| this.handle(g.clone(), w, cx)),
            cx.observe(&st, |this, _, cx| {
                this.changed(cx);
                cx.notify();
            }),
            // Closing the focused tab must not switch the shortcuts off.
            cx.on_focus_lost(window, |this, w, cx| this.focus.focus(w, cx)),
            cx.observe_window_appearance(window, |_, _, cx| {
                let s = settings(cx).clone();
                crate::theme::apply(&s, cx);
            }),
            cx.on_app_quit(|this, cx| {
                this.keep_all(cx);
                async {}
            }),
            // Closing the window drops this view before the app quits.
            cx.on_release(|this, cx| this.keep_all(cx)),
        ];
        let sidebar = cx.new(|cx| Sidebar::new(window, cx));
        let mut s = Self {
            focus,
            sidebar,
            console: None,
            vars: None,
            wizard: None,
            jump: None,
            jumped: None,
            usage: None,
            flow: cx.new(crate::usage::Flow::new),
            panes: vec![],
            at: 0,
            hint: None,
            spot: None,
            clicked: None,
            section: None,
            next_id: 0,
            closed: vec![],
            splits: session.splits,
            layout: String::new(),
            autosave: None,
            _subs,
        };
        if !settings(cx).onboarded {
            s.open_wizard(window, cx);
        }
        for p in session.panes {
            s.add_pane(s.panes.len(), p.column);
            let ix = s.panes.len() - 1;
            for g in p.groups {
                let id = s.fresh();
                let g = Group { id, name: g.name, hue: g.hue, folded: g.folded };
                s.panes[ix].groups.push(g);
            }
            for (i, t) in p.tabs.into_iter().enumerate() {
                if i == p.active {
                    s.panes[ix].active = s.panes[ix].tabs.len();
                }
                let group = t.group.and_then(|g| s.panes[ix].groups.get(g)).map(|g| g.id);
                if t.page != Page::Request {
                    // Nothing when its folder or environment is gone.
                    if let Some(tab) = s.page_tab(t.page, window, cx) {
                        if let Content::Runner(v) = &tab.content {
                            v.update(cx, |v, cx| v.set_order(t.order, cx));
                        }
                        s.panes[ix].tabs.push(Tab { pinned: t.pinned, group, ..tab });
                    }
                    continue;
                }
                // A clean tab shows the saved request, even if it changed on disk.
                let Some(draft) = t.request else { continue };
                let saved = state(cx).read(cx).saved(&draft.id).cloned();
                let r = saved.filter(|_| !t.dirty).unwrap_or(draft);
                let tab = s.request_tab(r, t.dirty, t.pinned, window, cx);
                if let Content::Request(v) = &tab.content {
                    v.update(cx, |v, cx| v.open_section(&t.section, window, cx));
                }
                s.panes[ix].tabs.push(Tab { group, ..tab });
            }
            let n = s.panes[ix].tabs.len();
            s.panes[ix].active = s.panes[ix].active.min(n.saturating_sub(1));
        }
        s.at = session.at.min(s.panes.len().saturating_sub(1));
        if s.panes.is_empty() {
            s.add_pane(0, 0);
        }
        s.tidy(cx);
        let shut = st.read(cx).store.shut_secrets();
        if shut > 0 {
            let which = if shut == 1 { "1 secret is".into() } else { format!("{shut} secrets are") };
            let m = format!(
                "{which} encrypted for another Windows account. Type them in again to use them here."
            );
            window.defer(cx, move |w, cx| toast_err(m, w, cx));
        }
        s
    }

    fn open_wizard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let w = cx.new(|cx| Wizard::new(window, cx));
        cx.subscribe_in(&w, window, |this, _, done: &Finished, window, cx| {
            this.wizard = None;
            this.focus.focus(window, cx);
            if let Some(r) = &done.0 {
                this.open_request(r.clone(), window, cx);
            }
            // Leave them looking at something they can send.
            if this.panes.iter().all(|p| p.tabs.is_empty()) {
                let first = state(cx)
                    .read(cx)
                    .collections
                    .first()
                    .and_then(|c| c.requests(None).first().map(|r| (*r).clone()));
                if let Some(r) = first {
                    this.open_request(r, window, cx);
                }
            }
            cx.notify();
        })
        .detach();
        self.wizard = Some(w);
        cx.notify();
    }

    // ---- tabs and panes -------------------------------------------------------

    fn fresh(&mut self) -> usize {
        self.next_id += 1;
        self.next_id
    }

    fn add_pane(&mut self, at: usize, column: usize) {
        let id = self.fresh();
        self.panes.insert(
            at,
            Pane {
                id,
                column,
                tabs: vec![],
                groups: vec![],
                active: 0,
                scroll: ScrollHandle::new(),
                seen: Default::default(),
            },
        );
    }

    fn request_tab(
        &mut self,
        r: Request,
        dirty: bool,
        pinned: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Tab {
        let v = cx.new(|cx| RequestView::new(r, dirty, window, cx));
        let _subs = vec![cx.subscribe(&v, |this, _, _: &DraftChanged, cx| {
            this.changed(cx);
            cx.notify();
        })];
        Tab { id: self.fresh(), content: Content::Request(v), pinned, group: None, _subs }
    }

    /// Show a tab that already exists, else build it.
    fn show(
        &mut self,
        same: impl Fn(&Content, &App) -> bool,
        make: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) -> Option<Tab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Prefer the pane in use, then any other.
        let mut order: Vec<usize> = (0..self.panes.len()).collect();
        order.sort_by_key(|i| *i != self.at);
        let found = order
            .into_iter()
            .find_map(|p| self.panes[p].tabs.iter().position(|t| same(&t.content, cx)).map(|t| (p, t)));
        if let Some((p, t)) = found {
            self.at = p;
            self.panes[p].active = t;
        } else if let Some(tab) = make(self, window, cx) {
            let p = &mut self.panes[self.at];
            let ix = if p.tabs.is_empty() { 0 } else { (p.active + 1).min(p.tabs.len()) };
            // Opened from a tab in a group, it stays outside: the group is what someone put in it.
            let next = p.tabs.get(p.active).and_then(|t| t.group);
            let ix = next.and_then(|g| p.tabs.iter().rposition(|t| t.group == Some(g))).map_or(ix, |i| i + 1);
            p.tabs.insert(ix, tab);
            p.active = ix;
            // Pinned tabs live in front.
            p.tidy();
        }
        self.changed(cx);
        cx.notify();
    }

    fn open_request(&mut self, r: Request, window: &mut Window, cx: &mut Context<Self>) {
        let id = r.id.clone();
        self.show(
            |c, cx| matches!(c, Content::Request(v) if v.read(cx).req.id == id),
            |this, w, cx| {
                let dirty = state(cx).read(cx).saved(&r.id).is_none() && !r.url.is_empty();
                let blank = r.url.is_empty();
                // Someone going through the headers of one request wants those of the next.
                let section = match this.active() {
                    Some(Content::Request(v)) => v.read(cx).picked(),
                    _ => this.section.clone(),
                };
                let tab = this.request_tab(r, dirty, false, w, cx);
                let Content::Request(v) = &tab.content else { return Some(tab) };
                if let Some(s) = section {
                    v.update(cx, |v, cx| v.open_section(&s, w, cx));
                }
                if blank {
                    // Once it is on screen, so typing goes straight into it.
                    let v = v.clone();
                    w.defer(cx, move |w, cx| v.read(cx).url_focus(cx).focus(w, cx));
                }
                Some(tab)
            },
            window,
            cx,
        );
    }

    /// A tab for anything but a request. `None` when what it shows does not exist.
    fn page_tab(&mut self, page: Page, w: &mut Window, cx: &mut Context<Self>) -> Option<Tab> {
        let mut _subs = vec![];
        let st = state(cx);
        let content = match page {
            Page::Request => return None,
            Page::Folder(id) => {
                // `new` can fail, so look for the folder first.
                st.read(cx).collection_of(&id)?;
                Content::Folder(cx.new(|cx| FolderView::new(id, w, cx).expect("folder exists")))
            }
            Page::Environment(id) => {
                if let Some(id) = &id {
                    st.read(cx).environments.iter().find(|e| e.id == *id)?;
                }
                Content::Env(cx.new(|cx| EnvView::new(id, false, w, cx)))
            }
            Page::Runner(id) => {
                st.read(cx).collection_of(&id)?;
                let v = cx.new(|cx| RunnerView::new(id, w, cx));
                _subs.push(cx.subscribe(&v, |this, _, _: &Arranged, cx| this.changed(cx)));
                Content::Runner(v)
            }
            Page::Logs => {
                let sources = st.read(cx).logs.clone();
                let v = cx.new(|cx| LogsView::new(sources, w, cx));
                v.update(cx, |v, cx| v.recall(LOGS_TAB, w, cx));
                _subs.push(cx.subscribe(&v, |_, _, e: &SourcesChanged, cx| {
                    let list = e.0.clone();
                    state(cx).update(cx, |s, cx| s.save_logs(list, cx));
                }));
                Content::Logs(v)
            }
            Page::LogSet(id) => {
                let sources = st.read(cx).log_set(&id)?.logs.clone();
                let v = cx.new(|cx| LogsView::new(sources, w, cx));
                v.update(cx, |v, cx| v.recall(&id, w, cx));
                _subs.push(cx.subscribe(&v, move |_, _, e: &SourcesChanged, cx| {
                    let logs = e.0.clone();
                    state(cx).update(cx, |s, cx| {
                        if let Some(set) = s.log_set(&id).cloned() {
                            s.save_log_set(LogSet { logs, ..set }, cx);
                        }
                    });
                }));
                Content::Logs(v)
            }
            Page::Cookies => Content::Cookies(cx.new(|cx| CookiesView::new(w, cx))),
            Page::Settings => Content::Settings(cx.new(|cx| SettingsView::new(w, cx))),
        };
        Some(Tab { id: self.fresh(), content, pinned: false, group: None, _subs })
    }

    fn tab_state(t: &Tab, cx: &App) -> TabState {
        let page = match &t.content {
            Content::Request(v) => {
                let v = v.read(cx);
                return TabState {
                    page: Page::Request,
                    request: Some(v.req.clone()),
                    pinned: t.pinned,
                    dirty: v.dirty,
                    section: v.picked().unwrap_or_default(),
                    ..Default::default()
                };
            }
            Content::Folder(v) => Page::Folder(v.read(cx).id.clone()),
            Content::Env(v) => Page::Environment(v.read(cx).id.clone()),
            Content::Runner(v) => {
                let v = v.read(cx);
                let (page, order) = (Page::Runner(v.folder.clone()), v.order().to_vec());
                return TabState { page, order, pinned: t.pinned, ..Default::default() };
            }
            Content::Logs(v) => match v.read(cx).whose() {
                LOGS_TAB => Page::Logs,
                id => Page::LogSet(id.into()),
            },
            Content::Cookies(_) => Page::Cookies,
            Content::Settings(_) => Page::Settings,
        };
        TabState { page, pinned: t.pinned, ..Default::default() }
    }

    fn handle(&mut self, g: Go, window: &mut Window, cx: &mut Context<Self>) {
        match g {
            Go::Request(r) => self.open_request(*r, window, cx),
            Go::Example(request, example) => {
                let Some(r) = state(cx).read(cx).saved(&request).cloned() else { return };
                self.open_request(r, window, cx);
                if let Some(Content::Request(v)) = self.active() {
                    v.update(cx, |v, cx| v.show_example(&example, cx));
                }
            }
            Go::Folder(id) => self.show(
                |c, cx| matches!(c, Content::Folder(v) if v.read(cx).id == id),
                |this, w, cx| this.page_tab(Page::Folder(id.clone()), w, cx),
                window,
                cx,
            ),
            Go::Environment(id) => self.open_env(Some(id), window, cx),
            Go::Globals => self.open_env(None, window, cx),
            Go::Runner(None) => {
                self.sidebar.update(cx, |s, cx| {
                    s.side = Side::Runner;
                    cx.notify();
                });
                edit(cx, |s| s.sidebar_open = true);
                cx.notify();
            }
            Go::Runner(Some(id)) => {
                // One tab per folder, so the runs of two can be compared. One that never ran is
                // only a choice of folder, so it shows the next instead.
                if state(cx).read(cx).collection_of(&id).is_some() {
                    self.reuse_runner(&id, cx);
                }
                self.show(
                    |c, cx| matches!(c, Content::Runner(v) if v.read(cx).folder == id),
                    |this, w, cx| this.page_tab(Page::Runner(id.clone()), w, cx),
                    window,
                    cx,
                );
                if let Some(Content::Runner(v)) = self.active().cloned() {
                    v.update(cx, |v, cx| v.refresh(cx));
                }
            }
            Go::Logs => self.show(
                |c, cx| matches!(c, Content::Logs(v) if v.read(cx).whose() == LOGS_TAB),
                |this, w, cx| this.page_tab(Page::Logs, w, cx),
                window,
                cx,
            ),
            Go::LogSet(id) => self.show(
                |c, cx| matches!(c, Content::Logs(v) if v.read(cx).whose() == id),
                |this, w, cx| this.page_tab(Page::LogSet(id.clone()), w, cx),
                window,
                cx,
            ),
            Go::RequestLogs(id) => {
                let Some(r) = state(cx).read(cx).saved(&id).cloned() else { return };
                self.open_request(r, window, cx);
                if let Some(Content::Request(v)) = self.active().cloned() {
                    v.update(cx, |v, cx| {
                        v.open_section("Logs", window, cx);
                        cx.notify();
                    });
                }
            }
            Go::Cookies => self.show(
                |c, _| matches!(c, Content::Cookies(_)),
                |this, w, cx| this.page_tab(Page::Cookies, w, cx),
                window,
                cx,
            ),
            Go::Settings => self.show(
                |c, _| matches!(c, Content::Settings(_)),
                |this, w, cx| this.page_tab(Page::Settings, w, cx),
                window,
                cx,
            ),
            Go::About => {
                self.handle(Go::Settings, window, cx);
                if let Some(Content::Settings(v)) = self.active() {
                    v.update(cx, |v, cx| v.show_about(cx));
                }
            }
            Go::Import => transfer::import(window, cx),
            Go::Export => transfer::export(window, cx),
            Go::Wizard => self.open_wizard(window, cx),
            Go::Refresh => {
                let s = state(cx).read(cx);
                let gone = |t: &&Tab| match &t.content {
                    Content::Logs(v) => {
                        let id = v.read(cx).whose();
                        id != LOGS_TAB && s.log_set(id).is_none()
                    }
                    _ => false,
                };
                let gone: Vec<usize> =
                    self.panes.iter().flat_map(|p| &p.tabs).filter(gone).map(|t| t.id).collect();
                gone.into_iter().for_each(|id| self.drop_tab(id, cx));
                for t in self.panes.iter().flat_map(|p| &p.tabs) {
                    if let Content::Request(v) = &t.content {
                        // The request that sent this may still be mid-update.
                        let v = v.clone();
                        cx.defer(move |cx| v.update(cx, |v, cx| v.refresh_saved(cx)));
                    }
                }
                cx.notify();
            }
            Go::Error(m) => toast_err(m, window, cx),
        }
    }

    /// Point a runner tab nobody ran yet at `id`, unless `id` has a tab already.
    fn reuse_runner(&mut self, id: &Id, cx: &mut Context<Self>) {
        let runner = |t: &Tab| match &t.content {
            Content::Runner(v) => Some(v.clone()),
            _ => None,
        };
        if self.panes.iter().flat_map(|p| &p.tabs).filter_map(runner).any(|v| v.read(cx).folder == *id) {
            return;
        }
        let Some(p) = self.panes.get(self.at) else { return };
        let front = p.tabs.get(p.active).into_iter().chain(&p.tabs);
        let idle = front.filter(|t| !t.pinned).filter_map(runner).find(|v| v.read(cx).is_fresh());
        if let Some(v) = idle {
            v.update(cx, |v, cx| v.aim(id.clone(), cx));
        }
    }

    fn open_env(&mut self, id: Option<Id>, window: &mut Window, cx: &mut Context<Self>) {
        self.show(
            |c, cx| matches!(c, Content::Env(v) if v.read(cx).id == id),
            |this, w, cx| this.page_tab(Page::Environment(id.clone()), w, cx),
            window,
            cx,
        );
    }

    fn active(&self) -> Option<&Content> {
        let p = self.panes.get(self.at)?;
        p.tabs.get(p.active).map(|t| &t.content)
    }

    fn find_tab(&self, id: usize) -> Option<(usize, usize)> {
        self.panes
            .iter()
            .enumerate()
            .find_map(|(p, pane)| pane.tabs.iter().position(|t| t.id == id).map(|t| (p, t)))
    }

    fn close(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.clicked = None;
        let Some((p, t)) = self.find_tab(id) else { return };
        if let Content::Request(v) = &self.panes[p].tabs[t].content {
            let v = v.read(cx);
            if v.dirty && !v.req.url.is_empty() {
                let this = cx.entity();
                return confirm(
                    format!("Close {} without saving?", v.req.name),
                    "Ctrl+Shift+T brings it back while the app is open.",
                    "Close",
                    window,
                    cx,
                    move |_, cx| this.update(cx, |this, cx| this.drop_tab(id, cx)),
                );
            }
        }
        self.drop_tab(id, cx);
    }

    fn drop_tab(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some((p, t)) = self.find_tab(id) else { return };
        let tab = self.panes[p].tabs.remove(t);
        match &tab.content {
            Content::Request(_) => self.closed.push(Self::tab_state(&tab, cx)),
            // These save a moment after typing; do it now instead.
            Content::Folder(v) => v.update(cx, |v, cx| v.flush(cx)),
            Content::Env(v) => v.update(cx, |v, cx| v.flush(cx)),
            _ => {}
        }
        let pane = &mut self.panes[p];
        if t < pane.active || pane.active >= pane.tabs.len() {
            pane.active = pane.active.saturating_sub(1);
        }
        self.tidy(cx);
        self.changed(cx);
        cx.notify();
    }

    fn close_many(&mut self, ids: Vec<usize>, window: &mut Window, cx: &mut Context<Self>) {
        for id in ids {
            self.close(id, window, cx);
        }
    }

    /// Remove empty panes, keep one, renumber columns.
    fn tidy(&mut self, _: &mut Context<Self>) {
        let here = self.panes.get(self.at).map(|p| p.id);
        if self.panes.iter().any(|p| !p.tabs.is_empty()) {
            self.panes.retain(|p| !p.tabs.is_empty());
        } else {
            self.panes.truncate(1);
        }
        self.panes.sort_by_key(|p| p.column);
        let mut columns: Vec<usize> = self.panes.iter().map(|p| p.column).collect();
        columns.dedup();
        for p in &mut self.panes {
            p.column = columns.iter().position(|c| *c == p.column).unwrap_or(0);
            p.tidy();
        }
        self.at = self.panes.iter().position(|p| Some(p.id) == here).unwrap_or(0);
    }

    /// The tab showing the saved request `id`.
    fn tab_of(&self, id: &Id, cx: &App) -> Option<usize> {
        let shows = |t: &&Tab| matches!(&t.content, Content::Request(v) if v.read(cx).req.id == *id);
        self.panes.iter().flat_map(|p| &p.tabs).find(shows).map(|t| t.id)
    }

    /// Something is dragged at `at`; note the part of the pane it would go to.
    /// `tab` is the tab it already has, if any.
    fn hover(
        &mut self,
        tab: Option<usize>,
        pane: usize,
        at: Point<Pixels>,
        area: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let new = if area.contains(&at) {
            let from = tab.and_then(|t| self.find_tab(t)).map(|(p, _)| &self.panes[p]);
            let filled = self.panes.iter().any(|p| p.id == pane && !p.tabs.is_empty());
            let only = from.is_some_and(|p| p.id == pane && p.tabs.len() == 1);
            let split = settings(cx).tools.panes && self.panes.len() < MAX_PANES && filled && !only;
            let zone = if split { Zone::at(at, area) } else { Zone::Middle };
            let gone = from.filter(|p| p.id != pane && p.tabs.len() == 1).map(|p| p.id);
            Some(Hint { pane, zone, gone })
        } else if self.hint.is_some_and(|h| h.pane == pane) {
            None
        } else {
            return;
        };
        if new != self.hint {
            self.hint = new;
            cx.notify();
        }
    }

    /// Drop a tab where the hint is.
    fn land(&mut self, tab: usize, pane: usize, cx: &mut Context<Self>) {
        let zone = self.hint.take().filter(|h| h.pane == pane).map_or(Zone::Middle, |h| h.zone);
        match self.find_tab(tab) {
            // Already here: only bring it to the front.
            Some((p, t)) if zone == Zone::Middle && self.panes[p].id == pane => {
                self.at = p;
                self.panes[p].active = t;
                self.changed(cx);
                cx.notify();
            }
            _ => {
                self.place(tab, pane, Spot::Last, None, zone, cx);
            }
        }
    }

    /// A tint over exactly the space a drop would fill, for the element it is drawn in:
    /// `pane` when the layout stays as it is, the whole work area when it changes.
    fn drop_tint(&self, pane: Option<usize>, cx: &App) -> Option<Div> {
        let h = self.hint.filter(|_| cx.has_active_drag())?;
        let k = skin(cx);
        let still = h.zone == Zone::Middle && h.gone.is_none();
        let [x, y, w, height] = match pane {
            Some(p) if still && p == h.pane => [0., 0., 1., 1.],
            None if !still => {
                let cells: Vec<_> = self.panes.iter().map(|p| (p.id, p.column)).collect();
                landing(&cells, h.gone, h.pane, h.zone)
            }
            _ => return None,
        };
        let tint =
            div().size_full().rounded(px(12.)).border_2().border_color(k.accent).bg(k.accent.opacity(0.22));
        let inset = if pane.is_some() { 0. } else { GUTTER };
        Some(
            div()
                .absolute()
                .left(relative(x))
                .top(relative(y))
                .w(relative(w))
                .h(relative(height))
                .p(px(inset))
                .child(tint),
        )
    }

    /// Drop a tab on `pane`, at `spot` among its tabs, or into a new split. Returns the group
    /// this made, which still needs a name.
    fn place(
        &mut self,
        id: usize,
        pane: usize,
        spot: Spot,
        pin: Option<bool>,
        zone: Zone,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        if spot.over() == Some(id) {
            return None;
        }
        let (p, t) = self.find_tab(id)?;
        let target = self.panes.iter().position(|x| x.id == pane)?;
        // Splitting a pane off its only tab would change nothing.
        if zone != Zone::Middle
            && (self.panes.len() >= MAX_PANES || (p == target && self.panes[p].tabs.len() == 1))
        {
            return None;
        }
        let mut tab = self.panes[p].tabs.remove(t);
        if let Some(v) = pin {
            tab.pinned = v;
        }
        let from = &mut self.panes[p];
        if t < from.active || from.active >= from.tabs.len() {
            from.active = from.active.saturating_sub(1);
        }
        let target = match zone {
            Zone::Middle => target,
            Zone::Down => {
                let c = self.panes[target].column;
                self.add_pane(target + 1, c);
                target + 1
            }
            Zone::Right => {
                let c = self.panes[target].column;
                self.panes.iter_mut().filter(|p| p.column > c).for_each(|p| p.column += 1);
                let at = self.panes.iter().rposition(|p| p.column == c).unwrap_or(target) + 1;
                self.add_pane(at, c + 1);
                at
            }
        };
        let mut made = None;
        if let Spot::With(b) = spot
            && self.panes[target].tabs.iter().any(|t| t.id == b && t.group.is_none() && !t.pinned)
        {
            made = Some(self.new_group(target, b));
        }
        let to = &mut self.panes[target];
        let at = |b: usize| to.tabs.iter().position(|t| t.id == b);
        let of = |b: usize| at(b).and_then(|i| to.tabs[i].group);
        let first = |g: usize| to.tabs.iter().position(|t| t.group == Some(g));
        let last = |g: usize| to.tabs.iter().rposition(|t| t.group == Some(g)).map(|i| i + 1);
        let (ix, group) = match spot {
            Spot::Last => (None, None),
            Spot::Before(b) => (at(b), of(b)),
            Spot::After(b) => (at(b).map(|i| i + 1), of(b)),
            Spot::With(b) => (at(b).map(|i| i + 1), of(b)),
            Spot::Join(g) => (last(g), Some(g)),
            Spot::Ahead(g) => (first(g), None),
        };
        let ix = ix.unwrap_or(to.tabs.len());
        tab.group = group;
        to.tabs.insert(ix, tab);
        to.active = ix;
        self.at = target;
        self.tidy(cx);
        self.changed(cx);
        cx.notify();
        made
    }

    /// A group with only the tab `id` in it.
    fn new_group(&mut self, pane: usize, id: usize) -> usize {
        let group = self.fresh();
        let p = &mut self.panes[pane];
        // The first colour that is free, or else the one used least.
        let used = |h: usize| p.groups.iter().filter(|g| g.hue == h).count();
        let hue = (0..6).min_by_key(|h| used(*h)).unwrap_or(0);
        p.groups.push(Group { id: group, name: "Group".into(), hue, folded: false });
        if let Some(t) = p.tabs.iter_mut().find(|t| t.id == id) {
            t.group = Some(group);
        }
        group
    }

    fn group(&mut self, id: usize) -> Option<&mut Group> {
        self.panes.iter_mut().flat_map(|p| &mut p.groups).find(|g| g.id == id)
    }

    fn name_group(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(g) = self.group(id) else { return };
        let name = g.name.clone();
        let this = cx.entity();
        ask("Name this group", &name, "Save", window, cx, move |name, _, cx| {
            this.update(cx, |this, cx| {
                if let Some(g) = this.group(id) {
                    g.name = name;
                    this.changed(cx);
                    cx.notify();
                }
            })
        });
    }

    /// Put a tab into a group of its pane, or take it out of the one it is in.
    fn regroup(&mut self, id: usize, group: Option<usize>, cx: &mut Context<Self>) {
        let Some((p, t)) = self.find_tab(id) else { return };
        let pane = self.panes[p].id;
        let spot = match (group, self.panes[p].tabs[t].group) {
            (Some(g), _) => Spot::Join(g),
            // Right behind the group, so it stays where the eye is.
            (None, Some(g)) => {
                let after = self.panes[p].tabs.iter().rfind(|t| t.group == Some(g) && t.id != id);
                let Some(after) = after.map(|t| t.id) else {
                    self.panes[p].tabs[t].group = None;
                    self.tidy(cx);
                    self.changed(cx);
                    return cx.notify();
                };
                self.place(id, pane, Spot::After(after), None, Zone::Middle, cx);
                if let Some((p, t)) = self.find_tab(id) {
                    self.panes[p].tabs[t].group = None;
                }
                self.tidy(cx);
                return;
            }
            _ => return,
        };
        self.place(id, pane, spot, Some(false), Zone::Middle, cx);
    }

    /// A tab is dragged over something in the strip.
    fn aim(
        &mut self,
        over: usize,
        at: Point<Pixels>,
        area: Bounds<Pixels>,
        spot: Spot,
        cx: &mut Context<Self>,
    ) {
        let new = if area.contains(&at) {
            Some(spot)
        } else if self.spot.and_then(Spot::over) == Some(over) {
            None
        } else {
            return;
        };
        if new != self.spot {
            self.spot = new;
            cx.notify();
        }
    }

    /// Drop a tab in the strip, where the hint is, or at the `usual` spot of what is under it.
    fn drop_on(
        &mut self,
        tab: usize,
        pane: usize,
        pinned: bool,
        usual: Spot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let spot = self.spot.take().filter(|s| s.over() == usual.over()).unwrap_or(usual);
        if let Some(g) = self.place(tab, pane, spot, Some(pinned), Zone::Middle, cx) {
            self.name_group(g, window, cx);
        }
    }

    /// Put a second copy of the current request beside it.
    fn split(&mut self, zone: Zone, window: &mut Window, cx: &mut Context<Self>) {
        if !settings(cx).tools.panes || self.panes.len() >= MAX_PANES {
            return;
        }
        let pane = &self.panes[self.at];
        let Some(tab) = pane.tabs.get(pane.active) else { return };
        let (pane_id, mut id) = (pane.id, tab.id);
        if pane.tabs.len() == 1 {
            // Nothing else to move over, so start a blank one there.
            let t = self.request_tab(Request::default(), false, false, window, cx);
            id = t.id;
            self.panes[self.at].tabs.push(t);
        }
        self.place(id, pane_id, Spot::Last, Some(false), zone, cx);
    }

    fn cycle(&mut self, by: isize, cx: &mut Context<Self>) {
        let p = &mut self.panes[self.at];
        if !p.tabs.is_empty() {
            p.active = (p.active as isize + by).rem_euclid(p.tabs.len() as isize) as usize;
            self.changed(cx);
            cx.notify();
        }
    }

    // ---- session ---------------------------------------------------------------

    fn changed(&mut self, cx: &mut Context<Self>) {
        let current = match self.active() {
            Some(Content::Request(v)) => Some(v.read(cx).req.id.clone()),
            Some(Content::Folder(v)) => Some(v.read(cx).id.clone()),
            Some(Content::Runner(v)) => Some(v.read(cx).folder.clone()),
            Some(Content::Logs(v)) => Some(v.read(cx).whose().into()),
            _ => None,
        };
        if let Some(Content::Request(v)) = self.active()
            && let Some(s) = v.read(cx).picked()
        {
            self.section = Some(s);
        }
        self.sidebar.update(cx, |s, cx| {
            if s.current != current {
                s.current = current;
                cx.notify();
            }
        });
        if self.autosave.is_none() {
            self.autosave = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(800)).await;
                let _ = this.update(cx, |this, cx| {
                    this.autosave = None;
                    this.save_session(cx);
                });
            }));
        }
    }

    /// Everything typed so far goes to disk, also what would be saved in a moment.
    pub fn keep_all(&mut self, cx: &mut App) {
        for t in self.panes.iter().flat_map(|p| &p.tabs) {
            match &t.content {
                Content::Folder(v) => v.update(cx, |v, cx| v.flush(cx)),
                Content::Env(v) => v.update(cx, |v, cx| v.flush(cx)),
                _ => {}
            }
        }
        if let Some(v) = self.vars.clone() {
            v.update(cx, |v, cx| v.flush(cx));
        }
        state(cx).update(cx, |s, cx| s.save_net(cx));
        self.save_session(cx);
    }

    fn save_session(&self, cx: &App) {
        let panes = self.panes.iter().map(|p| PaneState {
            tabs: p
                .tabs
                .iter()
                .map(|t| {
                    let group = p.groups.iter().position(|g| Some(g.id) == t.group);
                    TabState { group, ..Self::tab_state(t, cx) }
                })
                .collect(),
            active: p.active,
            column: p.column,
            groups: p
                .groups
                .iter()
                .map(|g| GroupState { name: g.name.clone(), hue: g.hue, folded: g.folded })
                .collect(),
        });
        let panes = panes.collect();
        let st = state(cx);
        let s = st.read(cx);
        let session = Session {
            panes,
            at: self.at,
            expanded: s.expanded.iter().cloned().collect(),
            splits: self.splits.clone(),
        };
        if let Err(e) = s.store.save("session", &session) {
            eprintln!("api-er: cannot save the session: {e:#}");
        }
    }

    // ---- drawing ---------------------------------------------------------------

    fn title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let k = skin(cx);
        let st = state(cx);
        let s = st.read(cx);
        // The wordmark reacts to whatever the focused tab is doing.
        let (key, m) = match self.active() {
            Some(Content::Request(v)) => v.read(cx).mood.clone(),
            _ => ("idle".into(), Mood::Idle),
        };
        let on = s.active_env();
        let label = on.map_or("No environment".to_owned(), |e| e.name.clone());
        // Windows draws its three buttons right of this row. The same room on the left
        // keeps the search box in the middle of the window.
        let balance = if cfg!(windows) { px(3. * 34. - 12. - 8.) } else { px(0.) };
        // For equal space above and below the row: no bottom border, which is invisible here,
        // and room for the line Windows draws over the window's top edge.
        let edge = if cfg!(windows) { px(1.) } else { px(0.) };
        TitleBar::new().bg(transparent_black()).h(rems(TITLE_HEIGHT)).border_b_0().pt(edge).child(
            h_flex()
                .size_full()
                .pl_1()
                .pr_2()
                .gap_3()
                .child(h_flex().flex_1().min_w_0().child(wordmark(1.25, m, key, cx)))
                .child(div().w(balance))
                .child(
                    h_flex()
                        .id("jump")
                        .occlude()
                        .w(rems(22.))
                        .h(rems(1.8))
                        .px_3()
                        .gap_2()
                        .rounded(px(9.))
                        .bg(k.surface)
                        .text_sm()
                        .text_color(k.muted)
                        .cursor_pointer()
                        .hover(|d| d.bg(k.raised))
                        .child(icon(IconName::Search).xsmall())
                        .child(div().flex_1().child("Jump to anything"))
                        .child(div().text_xs().child("Ctrl K"))
                        .on_click(cx.listener(|this, _, w, cx| this.toggle_jump(w, cx))),
                )
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .justify_end()
                        .gap_2()
                        .child(
                            div().occlude().min_w_0().child(
                                Button::new("env")
                                    .ghost()
                                    .small()
                                    .icon(icon(IconName::Layers).text_color(if on.is_some() {
                                        k.good
                                    } else {
                                        k.muted
                                    }))
                                    .label(label)
                                    .dropdown_caret(true)
                                    .dropdown(crate::env_menu::open),
                            ),
                        )
                        .child(
                            div().occlude().child(
                                tool("vars", IconName::Braces, "Variables, Ctrl+E")
                                    .selected(s.settings.vars_open)
                                    .on_click(|_, _, cx| edit(cx, |s| s.vars_open ^= true)),
                            ),
                        )
                        .child(
                            div().occlude().child(
                                tool(
                                    "look",
                                    if k.dark { IconName::Sun } else { IconName::Moon },
                                    "Light or dark",
                                )
                                .on_click(|_, _, cx| flip_look(cx)),
                            ),
                        ),
                ),
        )
    }

    fn rail(&self, cx: &mut Context<Self>) -> Div {
        let k = skin(cx);
        let s = settings(cx).clone();
        let side = self.sidebar.read(cx).side;
        let button = |id: &'static str, i: IconName, on: bool| {
            v_flex()
                .id(id)
                .w(rems(3.9))
                .py_1p5()
                .gap_1()
                .items_center()
                .rounded(px(10.))
                .cursor_pointer()
                .text_size(rems(0.66))
                .map(|d| {
                    if on {
                        d.bg(k.accent.opacity(0.16)).text_color(k.text)
                    } else {
                        d.text_color(k.muted).hover(|d| d.bg(k.surface).text_color(k.text))
                    }
                })
                .child(icon(i).size(rems(1.15)).text_color(if on { k.accent } else { k.muted }))
                .child(id)
        };
        let lit = |id: &'static str, on: bool, el: Stateful<Div>, cx: &App| {
            if !on {
                return el.test_support().into_any_element();
            }
            let key = SharedString::from(format!("lit-{id}"));
            animate(key, 220, el, cx, move |d, t| d.bg(k.accent.opacity(0.16 * t)))
        };
        let pick = |id: &'static str, i: IconName, to: Side| {
            let on = s.sidebar_open && side == to;
            let el = button(id, i, on).on_click(cx.listener(move |this, _, _, cx| {
                let open = settings(cx).sidebar_open;
                let same = this.sidebar.read(cx).side == to;
                this.sidebar.update(cx, |s, cx| {
                    s.side = to;
                    cx.notify();
                });
                edit(cx, |s| s.sidebar_open = !(open && same));
                cx.notify();
            }));
            lit(id, on, el, cx)
        };
        let go = |id: &'static str, i: IconName, on: bool, g: Go| {
            let el =
                button(id, i, on).on_click(move |_, _, cx| state(cx).update(cx, |s, cx| s.go(g.clone(), cx)));
            lit(id, on, el, cx)
        };
        let here = self.active();
        v_flex()
            .h_full()
            .pt(px(3.))
            .gap_1()
            .child(pick("Requests", IconName::Library, Side::Collections))
            .child(pick("Variables", IconName::Layers, Side::Environments))
            .when(s.tools.history, |d| d.child(pick("History", IconName::Clock, Side::History)))
            .when(s.tools.runner, |d| d.child(pick("Runner", IconName::ListChecks, Side::Runner)))
            .when(s.tools.logs, |d| {
                let on = s.sidebar_open && side == Side::Logs;
                let at_logs = matches!(here, Some(Content::Logs(_)));
                let el =
                    button("Logs", IconName::ScrollText, on).on_click(cx.listener(move |this, _, _, cx| {
                        this.sidebar.update(cx, |s, cx| {
                            s.side = Side::Logs;
                            cx.notify();
                        });
                        edit(cx, |s| s.sidebar_open = !on);
                        if !on && !at_logs {
                            state(cx).update(cx, |s, cx| s.go(Go::Logs, cx));
                        }
                        cx.notify();
                    }));
                d.child(lit("Logs", on, el, cx))
            })
            .when(s.tools.cookies, |d| {
                let on = matches!(here, Some(Content::Cookies(_)));
                d.child(go("Cookies", IconName::Cookie, on, Go::Cookies))
            })
            .child(div().flex_1())
            .child(go(
                "Settings",
                IconName::Settings,
                matches!(here, Some(Content::Settings(_))),
                Go::Settings,
            ))
    }

    fn tab(&self, pane: &Pane, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let k = skin(cx);
        let t = &pane.tabs[ix];
        let (id, pane_id, pinned) = (t.id, pane.id, t.pinned);
        let active = ix == pane.active;
        let (name, dirty, lead): (String, bool, AnyElement) = match &t.content {
            Content::Request(v) => {
                let v = v.read(cx);
                let lead = if v.is_repeating(cx) {
                    let dash = mood("many", Mood::Busy, 1.2, cx);
                    div().w(rems(2.3)).child(dash).into_any_element()
                } else if v.is_sending() {
                    div().w(rems(2.3)).child(mood(v.mood.0.clone(), v.mood.1, 1.2, cx)).into_any_element()
                } else {
                    badge(v.req.badge(), cx).into_any_element()
                };
                (v.req.name.clone(), v.dirty, lead)
            }
            other => {
                let (name, i) = match other {
                    Content::Folder(v) => (v.read(cx).title(cx), IconName::Folder),
                    Content::Env(v) => (v.read(cx).title(cx), IconName::Layers),
                    Content::Runner(v) => (v.read(cx).title.clone(), IconName::ListChecks),
                    Content::Logs(v) => {
                        let set = state(cx).read(cx).log_set(v.read(cx).whose());
                        (set.map_or("Logs".into(), |s| s.name.clone()), IconName::ScrollText)
                    }
                    Content::Cookies(_) => ("Cookies".into(), IconName::Cookie),
                    _ => ("Settings".into(), IconName::Settings),
                };
                let tint = if active { k.accent } else { k.muted };
                (name, false, icon(i).small().text_color(tint).into_any_element())
            }
        };
        let name = SharedString::from(name);
        let group = SharedString::from(format!("tab-{id}"));
        let this = cx.entity();
        let drag = DragTab { id, name: name.clone() };
        let hue = pane.groups.iter().find(|g| Some(g.id) == t.group).map(|g| k.hues[g.hue % 6]);
        let spot = self.spot.filter(|s| cx.has_active_drag() && s.over() == Some(id));
        let close = Button::new(("close", id)).ghost().xsmall().icon(icon(IconName::X)).on_click(
            cx.listener(move |this, _, w, cx| {
                cx.stop_propagation();
                this.clicked = None;
                this.close(id, w, cx)
            }),
        );
        let end = div()
            .relative()
            .flex_none()
            .size(rems(1.25))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .group_hover(group.clone(), |d| d.invisible())
                    .map(|d| match (dirty, pinned) {
                        (true, _) => d.child(div().size(rems(0.5)).rounded_full().bg(k.accent)),
                        (_, true) => d.child(icon(IconName::Pin).xsmall().text_color(k.muted)),
                        _ => d,
                    }),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .invisible()
                    .group_hover(group.clone(), |d| d.visible())
                    .child(close),
            );
        // Beside it a line, onto it the whole tab: the two will be one group.
        let mark = spot.map(|s| {
            let d = div().absolute().top_0().bottom_0();
            match s {
                Spot::Before(_) => d.left_0().w(px(3.)).rounded_full().bg(k.accent),
                Spot::After(_) => d.right_0().w(px(3.)).rounded_full().bg(k.accent),
                _ => d.left_0().right_0().rounded(px(9.)).border_2().border_color(k.accent),
            }
        });
        let el = h_flex()
            .id(("tab", id))
            .test_support()
            .test_support()
            .relative()
            .group(group)
            .flex_none()
            .max_w(rems(15.))
            .h(rems(2.))
            .pl_2p5()
            .pr_1()
            .gap_1p5()
            .rounded(px(9.))
            .text_sm()
            .cursor_pointer()
            .map(|d| {
                if active {
                    d.bg(k.raised).text_color(k.text).font_weight(FontWeight::MEDIUM)
                } else {
                    d.text_color(k.muted).hover(|d| d.bg(k.raised.opacity(0.6)).text_color(k.text))
                }
            })
            .when_some(hue, |d, c| {
                d.child(div().absolute().bottom_0().left_2().right_2().h(px(2.)).rounded_full().bg(c))
            })
            .child(lead)
            .child(div().min_w_0().truncate().child(name))
            .child(end)
            .children(mark)
            .on_click(cx.listener(move |this, e: &ClickEvent, w, cx| {
                // The second click may land on the next tab, when the first closed one.
                if this.clicked.replace(id) == Some(id) && e.click_count() == 2 {
                    this.clicked = None;
                    return this.close(id, w, cx);
                }
                if let Some((p, t)) = this.find_tab(id) {
                    this.at = p;
                    this.panes[p].active = t;
                    this.changed(cx);
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, w, cx| this.close(id, w, cx)))
            .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
            .drag_over::<DragTab>(move |d, _, _, _| d.bg(k.accent.opacity(0.18)))
            .on_drag_move(cx.listener(move |this, e: &DragMoveEvent<DragTab>, _, cx| {
                let at = e.event.position;
                this.aim(id, at, e.bounds, Spot::on_tab(id, pinned, at, e.bounds), cx)
            }))
            .on_drop(cx.listener(move |this, d: &DragTab, w, cx| {
                cx.stop_propagation();
                this.drop_on(d.id, pane_id, pinned, Spot::Before(id), w, cx)
            }))
            .context_menu(move |m, _, cx| {
                let act =
                    |label: &'static str,
                     i: IconName,
                     f: fn(&mut Self, usize, usize, &mut Window, &mut Context<Self>)| {
                        let this = this.clone();
                        PopupMenuItem::new(label)
                            .icon(icon(i))
                            .on_click(move |_, w, cx| this.update(cx, |this, cx| f(this, id, pane_id, w, cx)))
                    };
                let m = m.item(act(
                    if pinned { "Unpin" } else { "Pin" },
                    if pinned { IconName::PinOff } else { IconName::Pin },
                    |this, id, _, _, cx| {
                        if let Some((p, t)) = this.find_tab(id) {
                            this.panes[p].tabs[t].pinned ^= true;
                            this.panes[p].tidy();
                            this.changed(cx);
                            cx.notify();
                        }
                    },
                ));
                let content = |s: &Self| {
                    s.find_tab(id).map(|(p, t)| {
                        matches!(s.panes[p].tabs[t].content, Content::Request(_) | Content::Logs(_))
                    })
                };
                // Of the others there is only one.
                let mut m = m;
                if content(this.read(cx)) == Some(true) {
                    m = m.item(act("Duplicate", IconName::Copy, |this, id, _, w, cx| {
                        let Some((p, t)) = this.find_tab(id) else { return };
                        match &this.panes[p].tabs[t].content {
                            Content::Request(v) => {
                                let r = v.read(cx).req.duplicate();
                                this.open_request(r, w, cx);
                            }
                            Content::Logs(v) => v.clone().update(cx, |v, cx| v.duplicate(cx)),
                            _ => {}
                        }
                    }));
                }
                if !pinned {
                    let (mine, others) = {
                        let s = this.read(cx);
                        let p = s.panes.iter().find(|p| p.tabs.iter().any(|t| t.id == id));
                        let mine = p.and_then(|p| p.tabs.iter().find(|t| t.id == id)?.group);
                        let all = p.into_iter().flat_map(|p| &p.groups).filter(|g| Some(g.id) != mine);
                        (mine, all.map(|g| (g.id, g.name.clone())).collect::<Vec<_>>())
                    };
                    m = m.separator();
                    if mine.is_none() {
                        m = m.item(act("New group", IconName::Group, |this, id, _, w, cx| {
                            let Some((p, _)) = this.find_tab(id) else { return };
                            let g = this.new_group(p, id);
                            this.tidy(cx);
                            this.changed(cx);
                            cx.notify();
                            this.name_group(g, w, cx);
                        }));
                    }
                    for (g, name) in others {
                        let this = this.clone();
                        m = m.item(
                            PopupMenuItem::new(format!("Add to {name}"))
                                .icon(icon(IconName::Group))
                                .on_click(move |_, _, cx| {
                                    this.update(cx, |this, cx| this.regroup(id, Some(g), cx))
                                }),
                        );
                    }
                    if mine.is_some() {
                        m = m.item(act("Remove from group", IconName::Ungroup, |this, id, _, _, cx| {
                            this.regroup(id, None, cx)
                        }));
                    }
                    m = m.separator();
                }
                let m = if settings(cx).tools.panes {
                    m.item(act("Split right", IconName::Columns2, |this, id, pane, _, cx| {
                        this.place(id, pane, Spot::Last, None, Zone::Right, cx);
                    }))
                    .item(act(
                        "Split down",
                        IconName::Rows2,
                        |this, id, pane, _, cx| {
                            this.place(id, pane, Spot::Last, None, Zone::Down, cx);
                        },
                    ))
                } else {
                    m
                };
                m.separator()
                    .item(act("Close", IconName::X, |this, id, _, w, cx| this.close(id, w, cx)))
                    .item(act("Close others", IconName::ListX, |this, id, _, w, cx| {
                        let Some((p, _)) = this.find_tab(id) else { return };
                        let ids = this.panes[p]
                            .tabs
                            .iter()
                            .filter(|t| t.id != id && !t.pinned)
                            .map(|t| t.id)
                            .collect();
                        this.close_many(ids, w, cx)
                    }))
            });
        // A new tab makes room for itself.
        animate(("tab-in", id), 240, div().flex_none().overflow_hidden().child(el), cx, |d, t| {
            d.opacity(t).max_w(rems(15. * t))
        })
    }

    /// The name in front of a group. A click folds the group, a drop on it joins.
    fn chip(&self, pane: usize, g: &Group, n: usize, cx: &mut Context<Self>) -> AnyElement {
        let k = skin(cx);
        let (id, hue) = (g.id, k.hues[g.hue % 6]);
        let spot = self.spot.filter(|s| cx.has_active_drag() && s.over() == Some(id));
        let this = cx.entity();
        let folded = g.folded;
        h_flex()
            .id(("group", id))
            .test_support()
            .relative()
            .flex_none()
            .max_w(rems(12.))
            .h(rems(1.5))
            .px_2()
            .gap_1()
            .rounded(px(7.))
            .bg(hue.opacity(0.24))
            .border_1()
            .border_color(if matches!(spot, Some(Spot::Join(_))) { k.accent } else { hue.opacity(0.24) })
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .hover(|d| d.bg(hue.opacity(0.36)))
            .child(div().size(rems(0.5)).flex_none().rounded_full().bg(hue))
            .child(div().min_w_0().truncate().child(g.name.clone()))
            .when(folded, |d| d.child(div().text_color(k.muted).child(n.to_string())))
            .when(matches!(spot, Some(Spot::Ahead(_))), |d| {
                d.child(div().absolute().left_0().top_0().bottom_0().w(px(3.)).rounded_full().bg(k.accent))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(g) = this.group(id) {
                    g.folded ^= true;
                    this.changed(cx);
                    cx.notify();
                }
            }))
            .on_drag_move(cx.listener(move |this, e: &DragMoveEvent<DragTab>, _, cx| {
                let at = e.event.position;
                let front = (at.x - e.bounds.left()) / e.bounds.size.width < 0.3;
                this.aim(id, at, e.bounds, if front { Spot::Ahead(id) } else { Spot::Join(id) }, cx)
            }))
            .on_drop(cx.listener(move |this, d: &DragTab, w, cx| {
                cx.stop_propagation();
                this.drop_on(d.id, pane, false, Spot::Join(id), w, cx)
            }))
            .context_menu(move |m, _, _| {
                let act =
                    |label: &'static str,
                     i: IconName,
                     f: fn(&mut Self, usize, &mut Window, &mut Context<Self>)| {
                        let this = this.clone();
                        PopupMenuItem::new(label)
                            .icon(icon(i))
                            .on_click(move |_, w, cx| this.update(cx, |this, cx| f(this, id, w, cx)))
                    };
                m.item(act("Rename", IconName::Pencil, |this, id, w, cx| this.name_group(id, w, cx)))
                    .item(act("Next colour", IconName::Palette, |this, id, _, cx| {
                        if let Some(g) = this.group(id) {
                            g.hue = (g.hue + 1) % 6;
                            this.changed(cx);
                            cx.notify();
                        }
                    }))
                    .item(act("Ungroup", IconName::Ungroup, |this, id, _, cx| {
                        for t in this.panes.iter_mut().flat_map(|p| &mut p.tabs) {
                            t.group = t.group.filter(|g| *g != id);
                        }
                        this.tidy(cx);
                        this.changed(cx);
                        cx.notify();
                    }))
                    .separator()
                    .item(act("Close group", IconName::ListX, |this, id, w, cx| {
                        let all = this.panes.iter().flat_map(|p| &p.tabs);
                        let ids = all.filter(|t| t.group == Some(id)).map(|t| t.id).collect();
                        this.close_many(ids, w, cx)
                    }))
            })
            .into_any_element()
    }

    fn strip(&self, pane: &Pane, pinned: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let k = skin(cx);
        let pane_id = pane.id;
        let mut tabs = vec![];
        let mut front = None;
        for (i, t) in pane.tabs.iter().enumerate().filter(|(_, t)| t.pinned == pinned) {
            let g = pane.groups.iter().find(|g| Some(g.id) == t.group);
            if let Some(g) = g
                && (i == 0 || pane.tabs[i - 1].group != t.group)
            {
                let n = pane.tabs.iter().filter(|t| t.group == Some(g.id)).count();
                tabs.push(self.chip(pane_id, g, n, cx));
            }
            if i == pane.active {
                front = Some((t.id, tabs.len()));
            } else if g.is_some_and(|g| g.folded) {
                continue;
            }
            tabs.push(self.tab(pane, i, cx));
        }
        if let Some((id, at)) = front.filter(|_| !pinned)
            && pane.seen.replace(id) != id
        {
            pane.scroll.scroll_to_item(at);
        }
        h_flex()
            .id(if pinned { "pinned" } else { "tabs" })
            .flex_1()
            .min_w_0()
            .gap_1()
            // Pinned tabs wrap, so all of them stay in sight.
            .map(|d| if pinned { d.flex_wrap() } else { d.overflow_x_scroll().track_scroll(&pane.scroll) })
            .drag_over::<DragTab>(move |d, _, _, _| d.bg(k.accent.opacity(0.08)))
            .on_drop(cx.listener(move |this, d: &DragTab, _, cx| {
                this.spot = None;
                this.place(d.id, pane_id, Spot::Last, Some(pinned), Zone::Middle, cx);
            }))
            .children(tabs)
            // The room beside the tabs. The one with the pinned tabs above it needs none.
            .when(!pinned || pane.tabs.iter().all(|t| t.pinned), |d| {
                d.child(
                    div()
                        .id("room")
                        .flex_1()
                        .self_stretch()
                        .min_h(rems(1.8))
                        .on_click(cx.listener(|this, e: &ClickEvent, w, cx| {
                            // Both clicks have to land here: a tab may have closed under the first.
                            if this.clicked.replace(ROOM) == Some(ROOM) && e.click_count() == 2 {
                                this.clicked = None;
                                this.open_request(Request::default(), w, cx);
                            }
                        }))
                        .test_support(),
                )
            })
    }

    fn pane(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let k = skin(cx);
        let pane = &self.panes[ix];
        let pane_id = pane.id;
        let tools = settings(cx).tools;
        let content: AnyElement = match pane.tabs.get(pane.active) {
            None => self.welcome(cx),
            Some(t) => {
                let el = match t.content.clone() {
                    Content::Request(v) => div().size_full().child(v),
                    Content::Folder(v) => div().size_full().child(v),
                    Content::Env(v) => div().size_full().child(v),
                    Content::Runner(v) => div().size_full().child(v),
                    Content::Logs(v) => div().size_full().p_3().child(v),
                    Content::Cookies(v) => div().size_full().p_3().child(v),
                    Content::Settings(v) => div().size_full().child(v),
                };
                reveal(("content", t.id), el, cx)
            }
        };
        // Only while something is in the air; otherwise clicks go straight through.
        let zones = cx.has_active_drag().then(|| {
            div()
                .id("drop")
                .absolute()
                .inset_0()
                .on_drag_move(cx.listener(move |this, e: &DragMoveEvent<DragTab>, _, cx| {
                    let id = e.drag(cx).id;
                    this.hover(Some(id), pane_id, e.event.position, e.bounds, cx)
                }))
                .on_drag_move(cx.listener(move |this, e: &DragMoveEvent<DragItem>, _, cx| {
                    let id = e.drag(cx).id.clone();
                    if state(cx).read(cx).saved(&id).is_some() {
                        this.hover(this.tab_of(&id, cx), pane_id, e.event.position, e.bounds, cx)
                    }
                }))
                .on_drop(cx.listener(move |this, d: &DragTab, _, cx| this.land(d.id, pane_id, cx)))
                .on_drop(cx.listener(move |this, d: &DragItem, w, cx| {
                    let Some(r) = state(cx).read(cx).saved(&d.id).cloned() else { return };
                    if this.tab_of(&d.id, cx).is_none() {
                        this.at = this.panes.iter().position(|p| p.id == pane_id).unwrap_or(0);
                        this.open_request(r, w, cx);
                    }
                    if let Some(t) = this.tab_of(&d.id, cx) {
                        this.land(t, pane_id, cx);
                    }
                }))
        });
        let many = self.panes.len() > 1;
        // With nothing but pinned tabs there is no second row to fill.
        let all_pins = !pane.tabs.is_empty() && pane.tabs.iter().all(|t| t.pinned);
        let has_pins = !all_pins && pane.tabs.iter().any(|t| t.pinned);
        let telnet = tools.telnet;
        v_flex()
            .id(("pane", pane_id))
            .test_support()
            .size_full()
            .rounded(px(12.))
            .bg(k.surface)
            .border_1()
            .border_color(if many && ix == self.at { k.accent.opacity(0.6) } else { k.surface })
            .overflow_hidden()
            .capture_any_mouse_down(cx.listener(move |this, _, _, cx| {
                if let Some(i) = this.panes.iter().position(|p| p.id == pane_id)
                    && i != this.at
                {
                    this.at = i;
                    this.changed(cx);
                    cx.notify();
                }
            }))
            .when(has_pins, |d| {
                d.child(
                    h_flex().rounded_t(CORNER).bg(k.well).px_2().pt_1p5().child(self.strip(pane, true, cx)),
                )
            })
            .child(
                h_flex()
                    .flex_none()
                    .when(!has_pins, |d| d.rounded_t(CORNER))
                    .bg(k.well)
                    .px_2()
                    .pt_1p5()
                    .pb_1p5()
                    .gap_1()
                    .child(self.strip(pane, all_pins, cx))
                    .child(if telnet {
                        let this = cx.entity();
                        Button::new("new")
                            .ghost()
                            .small()
                            .icon(icon(IconName::Plus))
                            .dropdown_menu(move |m, _, _| {
                                let (a, b) = (this.clone(), this.clone());
                                m.item(
                                    PopupMenuItem::new("HTTP request").icon(icon(IconName::Globe)).on_click(
                                        move |_, w, cx| {
                                            a.update(cx, |t, cx| t.open_request(Request::default(), w, cx))
                                        },
                                    ),
                                )
                                .item(
                                    PopupMenuItem::new("Telnet").icon(icon(IconName::Plug)).on_click(
                                        move |_, w, cx| {
                                            b.update(cx, |t, cx| t.open_request(Request::telnet(), w, cx))
                                        },
                                    ),
                                )
                            })
                            .into_any_element()
                    } else {
                        tool("new", IconName::Plus, "New request, Ctrl+T")
                            .on_click(
                                cx.listener(|this, _, w, cx| this.open_request(Request::default(), w, cx)),
                            )
                            .into_any_element()
                    })
                    .when(tools.panes && self.panes.len() < MAX_PANES, |d| {
                        d.child(tool("split", IconName::Columns2, "Split right, Ctrl+\\").on_click(
                            cx.listener(move |this, _, w, cx| {
                                this.at = this.panes.iter().position(|p| p.id == pane_id).unwrap_or(0);
                                this.split(Zone::Right, w, cx)
                            }),
                        ))
                    }),
            )
            .child(div().relative().flex_1().min_h_0().child(content).children(zones))
            .relative()
            .children(self.drop_tint(Some(pane_id), cx))
            .into_any_element()
    }

    /// An empty pane: the ways to begin, and what was sent last.
    fn welcome(&self, cx: &mut Context<Self>) -> AnyElement {
        let k = skin(cx);
        let mut last: Vec<Request> = vec![];
        for h in &state(cx).read(cx).history {
            if last.len() == 5 {
                break;
            }
            if !last.iter().any(|r| (&r.method, &r.url) == (&h.request.method, &h.request.url)) {
                last.push(h.request.clone());
            }
        }
        let mut recent = vec![];
        for (i, r) in last.into_iter().enumerate() {
            let url = r.url.split("://").last().unwrap_or_default().to_owned();
            recent.push(
                h_flex()
                    .id(("recent", i))
                    .w_full()
                    .h(rems(2.1))
                    .gap_2()
                    .px_3()
                    .rounded(px(7.))
                    .text_sm()
                    .cursor_pointer()
                    .hover(|d| d.bg(k.raised))
                    .child(badge(r.badge(), cx))
                    .child(div().flex_1().min_w_0().truncate().child(url))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        // A copy, as from the history: the saved request stays as it is.
                        let r = Request { id: api_er_core::new_id(), ..r.clone() };
                        this.open_request(r, w, cx)
                    })),
            );
        }
        let hint = |keys: &'static str, what: &'static str| {
            h_flex()
                .gap_3()
                .text_sm()
                .child(div().w(rems(5.5)).text_right().text_color(k.muted).child(keys))
                .child(what)
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_6()
            .px_4()
            .child(wordmark(2.6, Mood::Happy, "welcome", cx))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("start")
                            .primary()
                            .icon(icon(IconName::Plus))
                            .label("New request")
                            .on_click(
                                cx.listener(|this, _, w, cx| this.open_request(Request::default(), w, cx)),
                            ),
                    )
                    .child(
                        Button::new("import")
                            .icon(icon(IconName::Download))
                            .label("Import")
                            .on_click(|_, w, cx| transfer::import(w, cx)),
                    ),
            )
            .when(!recent.is_empty(), |d| {
                d.child(
                    v_flex()
                        .w_full()
                        .max_w(rems(28.))
                        .child(div().px_3().pb_1().text_xs().text_color(k.muted).child("Sent lately"))
                        .children(recent),
                )
            })
            .child(
                v_flex()
                    .gap_1()
                    .child(hint("Ctrl Enter", "Send"))
                    .child(hint("Ctrl K", "Jump to anything"))
                    .child(hint("Ctrl S", "Save")),
            )
            .into_any_element()
    }

    fn status_bar(&self, cx: &mut Context<Self>) -> Div {
        let k = skin(cx);
        let s = settings(cx).clone();
        let sent = state(cx).read(cx).console.len();
        h_flex()
            .flex_none()
            .h(rems(2.1))
            .px_2()
            .gap_2()
            .text_sm()
            .text_color(k.muted)
            .child(
                tool("side", IconName::PanelLeft, "Sidebar, Ctrl+B")
                    .on_click(|_, _, cx| edit(cx, |s| s.sidebar_open ^= true)),
            )
            .when(s.tools.console, |d| {
                d.child(
                    Button::new("console")
                        .ghost()
                        .small()
                        .icon(icon(IconName::SquareTerminal))
                        .label("Console")
                        .when(sent > 0, |b| {
                            b.child(
                                div()
                                    .id("sent")
                                    .min_w(rems(1.15))
                                    .px_1p5()
                                    .rounded_full()
                                    .bg(k.accent.opacity(0.18))
                                    .text_xs()
                                    .text_center()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(k.accent)
                                    .child(sent.to_string())
                                    .test_support(),
                            )
                        })
                        .selected(self.console.is_some())
                        .on_click(cx.listener(|this, _, w, cx| this.toggle_console(w, cx))),
                )
            })
            .child(div().flex_1())
            .children(self.update_notice(cx))
            .when((s.scale - 1.).abs() > 0.01, |d| {
                d.child(
                    Button::new("zoom")
                        .ghost()
                        .small()
                        .label(format!("{:.0}%", s.scale * 100.))
                        .tip("Back to 100%")
                        .on_click(|_, _, cx| edit(cx, |s| s.scale = 1.)),
                )
            })
            .child(self.flow.clone())
            .children(self.usage.clone())
    }

    /// A newer version is out: where to get it, and a way to say no.
    fn update_notice(&self, cx: &App) -> Option<AnyElement> {
        let k = skin(cx);
        let st = state(cx).read(cx);
        let v = st.updates.news().filter(|_| st.settings.updates)?.to_owned();
        let page = update::page(&v);
        let el = h_flex()
            .id("update")
            .rounded_full()
            .bg(k.accent.opacity(0.14))
            .child(
                Button::new("get-update")
                    .ghost()
                    .xsmall()
                    .icon(icon(IconName::Sparkles).text_color(k.accent))
                    .label(format!("{v} is out"))
                    .tip("Read what is new, on GitHub")
                    .on_click(move |_, _, cx| cx.open_url(&page)),
            )
            .child(
                tool("skip-update", IconName::X, "Not this one")
                    .xsmall()
                    .on_click(|_, _, cx| state(cx).update(cx, |s, cx| s.close_update(cx))),
            )
            .test_support();
        Some(el.into_any_element())
    }

    fn toggle_console(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.console = match self.console.take() {
            Some(_) => None,
            None => Some(cx.new(|cx| Console::new(window, cx))),
        };
        cx.notify();
    }

    /// The pane exists only while it is open.
    fn vars_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<VarsPane>> {
        if !settings(cx).vars_open {
            if let Some(v) = self.vars.take() {
                // Saving notifies this view, so not in the middle of drawing it.
                cx.defer(move |cx| v.update(cx, |v, cx| v.flush(cx)));
            }
        } else if self.vars.is_none() {
            self.vars = Some(cx.new(|cx| VarsPane::new(window, cx)));
        }
        self.vars.clone()
    }

    fn toggle_jump(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.jump.is_some() {
            self.end_jump(cx);
        } else {
            let j = cx.new(|cx| Jump::new(window, cx));
            let sub = cx.subscribe_in(&j, window, |this, _, _: &Closed, w, cx| {
                if this.jump.is_some() {
                    this.focus.focus(w, cx);
                    this.end_jump(cx);
                }
            });
            self.jump = Some((j, sub));
        }
        cx.notify();
    }

    fn end_jump(&mut self, cx: &mut Context<Self>) {
        self.jumped = self.jump.take().map(|j| j.0).filter(|_| settings(cx).animations);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LEAVE).await;
            let _ = this.update(cx, |this, cx| {
                this.jumped = None;
                cx.notify();
            });
        })
        .detach();
    }

    /// Over an editor, an answer or a log it is the text there that changes.
    fn zoom(&mut self, by: f32, cx: &mut Context<Self>) {
        if crate::zoom::over(cx) {
            crate::zoom::text(by, cx);
            return;
        }
        edit(cx, |s| {
            s.scale = if by == 0. { 1. } else { (s.scale * 20. + by).round().clamp(16., 32.) / 20. }
        });
    }
}

impl Pane {
    /// Pinned tabs first and those of a group side by side, keeping their order and the active tab.
    fn tidy(&mut self) {
        let here = self.tabs.get(self.active).map(|t| t.id);
        self.tabs.sort_by_key(|t| !t.pinned);
        for t in &mut self.tabs {
            t.group = t.group.filter(|g| !t.pinned && self.groups.iter().any(|x| x.id == *g));
        }
        self.groups.retain(|g| self.tabs.iter().any(|t| t.group == Some(g.id)));
        // A group is where its first tab is.
        let first = |g: usize| self.tabs.iter().position(|t| t.group == Some(g));
        let at: Vec<_> =
            self.tabs.iter().enumerate().map(|(i, t)| t.group.and_then(first).unwrap_or(i)).collect();
        let mut tabs: Vec<_> = at.into_iter().zip(std::mem::take(&mut self.tabs)).collect();
        tabs.sort_by_key(|t| t.0);
        self.tabs = tabs.into_iter().map(|t| t.1).collect();
        self.active = self.tabs.iter().position(|t| Some(t.id) == here).unwrap_or(0);
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let s = settings(cx).clone();
        let vars = self.vars_pane(window, cx);
        if !s.tools.console {
            self.console = None;
        }
        if s.usage != self.usage.is_some() {
            self.usage = s.usage.then(|| cx.new(crate::usage::Usage::new));
        }
        let base =
            v_flex().size_full().bg(k.backdrop()).text_color(k.text).font_family(crate::theme::UI_FONT);
        if let Some(w) = &self.wizard {
            return base
                .child(TitleBar::new().bg(transparent_black()).border_b_0())
                .child(div().flex_1().min_h_0().child(w.clone()))
                .child(crate::float::float(cx))
                .into_any_element();
        }
        let columns = self.panes.iter().map(|p| p.column).max().unwrap_or(0) + 1;
        // Ids carry the layout, so sizes start even whenever it changes.
        let layout = self.panes.iter().map(|p| p.id.to_string()).collect::<Vec<_>>().join("-");
        if self.layout != layout {
            // What was saved is for the layout the app starts with.
            let same = self.splits.get("columns").is_none_or(|s| s.len() == columns);
            if !self.layout.is_empty() || !same {
                self.splits.clear();
            }
            self.layout = layout.clone();
        }
        let kept = |name: &str, n: usize| self.splits.get(name).filter(|s| s.len() == n).cloned();
        let this = cx.entity();
        let keep = |name: String| {
            let this = this.clone();
            move |split: &Entity<ResizableState>, _: &mut Window, cx: &mut App| {
                let now = shares(split, cx);
                this.update(cx, |this, cx| {
                    this.splits.insert(name.clone(), now);
                    this.changed(cx);
                })
            }
        };
        let wide = kept("columns", columns);
        let mut body = h_resizable(SharedString::from(format!("columns-{layout}")))
            .with_handle_appearance(grip())
            .on_resize(keep("columns".into()));
        for c in 0..columns {
            let name = format!("rows-{c}");
            let rows: Vec<_> = (0..self.panes.len()).filter(|i| self.panes[*i].column == c).collect();
            let high = kept(&name, rows.len());
            let mut col = v_resizable(SharedString::from(format!("rows-{layout}-{c}")))
                .with_handle_appearance(grip())
                .on_resize(keep(name));
            for (n, ix) in rows.into_iter().enumerate() {
                col = col.child(
                    part(high.as_ref().map(|s| s[n]))
                        .size_range(px(180.)..Pixels::MAX)
                        .child(div().size_full().p(px(GUTTER)).child(self.pane(ix, cx))),
                );
            }
            body = body.child(part(wide.as_ref().map(|s| s[c])).size_range(px(280.)..Pixels::MAX).child(col));
        }
        // A closed pane is hidden, not left out, so it comes back at the size it had.
        let side = |open: bool, size: Pixels, range: std::ops::Range<Pixels>| {
            resizable_panel().visible(open).fixed().size(size).size_range(range)
        };
        let view = window.viewport_size();
        let sidebar = s.panes.sidebar.map_or(px(280. * s.scale), px);
        let console = s.panes.console.map_or(px(260.), px).min(view.height * 0.7);
        // Wide enough to read values, without squeezing the request in a small window. One that
        // was dragged leaves the request the least it needs.
        let room = view.width - px(400.) - if s.sidebar_open { sidebar } else { px(0.) };
        let aside = match s.panes.vars {
            Some(w) => px(w).min(room).max(px(240.)),
            None => px(440. * s.scale).min(view.width * 0.32),
        };
        // The new size, for a pane that is open and was the one dragged.
        let moved = |split: &Entity<ResizableState>, i: usize, was: Pixels, cx: &App| {
            let now = split.read(cx).sizes().get(i).copied().unwrap_or_default();
            (now > px(0.) && (now - was).abs() > px(0.5)).then(|| now.as_f32())
        };
        let work = v_resizable("work")
            .with_handle_appearance(grip())
            .on_resize(move |split, _, cx| {
                if let Some(h) = moved(split, 1, console, cx) {
                    edit(cx, |s| s.panes.console = Some(h))
                }
            })
            .child(
                resizable_panel()
                    .child(div().relative().size_full().child(body).children(self.drop_tint(None, cx))),
            )
            .child(
                side(self.console.is_some(), console, px(120.)..px(900.)).children(
                    self.console
                        .clone()
                        .map(|c| slide("console-in", 0., 28., div().size_full().p(px(GUTTER)).child(c), cx)),
                ),
            );
        let main = h_resizable("main")
            .with_handle_appearance(grip())
            .on_resize(move |split, _, cx| {
                let (left, right) = (moved(split, 0, sidebar, cx), moved(split, 2, aside, cx));
                edit(cx, |s| {
                    s.panes.sidebar = left.or(s.panes.sidebar);
                    s.panes.vars = right.or(s.panes.vars);
                })
            })
            .child(side(s.sidebar_open, sidebar, px(180.)..px(640.)).child(slide(
                "sidebar-in",
                -28.,
                0.,
                div().size_full().p(px(GUTTER)).child(self.sidebar.clone()),
                cx,
            )))
            .child(resizable_panel().child(work))
            .child(side(vars.is_some(), aside, px(240.)..px(760.)).children(vars.map(|v| {
                slide(
                    "vars-in",
                    28.,
                    0.,
                    div()
                        .size_full()
                        .p(px(GUTTER))
                        .child(div().id("vars-pane").test_support().size_full().child(v)),
                    cx,
                )
            })));
        base.key_context("Shell")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Send, w, cx| {
                if let Some(Content::Request(v)) = this.active().cloned() {
                    v.update(cx, |v, cx| v.send(w, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &Save, w, cx| {
                if let Some(Content::Request(v)) = this.active().cloned() {
                    v.update(cx, |v, cx| v.save(w, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &NewTab, w, cx| this.open_request(Request::default(), w, cx)))
            .on_action(cx.listener(|this, _: &NewTelnet, w, cx| this.open_request(Request::telnet(), w, cx)))
            .on_action(cx.listener(|this, _: &CloseTab, w, cx| {
                let p = &this.panes[this.at];
                if let Some(id) = p.tabs.get(p.active).map(|t| t.id) {
                    this.close(id, w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ReopenTab, w, cx| {
                if let Some(t) = this.closed.pop() {
                    let Some(r) = t.request else { return };
                    let id = r.id.clone();
                    this.show(
                        |c, cx| matches!(c, Content::Request(v) if v.read(cx).req.id == id),
                        |this, w, cx| Some(this.request_tab(r, t.dirty, t.pinned, w, cx)),
                        w,
                        cx,
                    );
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, _, cx| this.cycle(1, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, _, cx| this.cycle(-1, cx)))
            .on_action(cx.listener(|this, _: &SplitRight, w, cx| this.split(Zone::Right, w, cx)))
            .on_action(cx.listener(|this, _: &SplitDown, w, cx| this.split(Zone::Down, w, cx)))
            .on_action(cx.listener(|this, _: &JumpTo, w, cx| this.toggle_jump(w, cx)))
            .on_action(|_: &ToggleSidebar, _, cx| edit(cx, |s| s.sidebar_open ^= true))
            .on_action(|_: &ToggleVariables, _, cx| edit(cx, |s| s.vars_open ^= true))
            .on_action(cx.listener(|this, _: &ToggleConsole, w, cx| {
                if settings(cx).tools.console {
                    this.toggle_console(w, cx)
                }
            }))
            .on_action(|_: &OpenSettings, _, cx| state(cx).update(cx, |s, cx| s.go(Go::Settings, cx)))
            .on_action(|_: &ImportFiles, w, cx| transfer::import(w, cx))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.zoom(1., cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.zoom(-1., cx)))
            .on_action(cx.listener(|this, _: &ZoomReset, _, cx| this.zoom(0., cx)))
            .on_action(|_: &FlipLook, _, cx| flip_look(cx))
            .on_drop(|f: &ExternalPaths, w, cx| transfer::import_files(f.paths().to_vec(), w, cx))
            .child(crate::wheel::watch(cx))
            .child(crate::zoom::watch(cx))
            .child(self.title_bar(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .px_1()
                    .gap_1()
                    // The gutter above the cards counts as title bar to the eye, so tuck it under.
                    .mt(px(-GUTTER))
                    .child(self.rail(cx))
                    .child(div().flex_1().min_w_0().h_full().child(main)),
            )
            .child(self.status_bar(cx))
            .relative()
            .when_some(self.jump.as_ref().map(|j| j.0.clone()), |d, j| {
                let shade = if k.dark { 0.35 } else { 0.18 };
                let back = div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .justify_center()
                    .items_start()
                    .pt(rems(5.))
                    .bg(black().opacity(shade))
                    .child(slide("jump-in", 0., -16., div().child(j), cx));
                d.child(animate("shade", 180, back, cx, move |d, t| d.bg(black().opacity(shade * t))))
            })
            .when_some(self.jumped.clone().filter(|_| self.jump.is_none()), |d, j| {
                let el =
                    div().absolute().inset_0().flex().justify_center().items_start().pt(rems(5.)).child(j);
                d.child(unpop("jump-out", el, cx))
            })
            .child(crate::float::float(cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Zone, landing};

    #[test]
    fn hint_matches_the_new_layout() {
        let near = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.001);
        // One pane: a split takes the other half.
        assert!(near(landing(&[(1, 0)], None, 1, Zone::Right), [0.5, 0., 0.5, 1.]));
        assert!(near(landing(&[(1, 0)], None, 1, Zone::Down), [0., 0.5, 1., 0.5]));
        // Two columns become three.
        let two = [(1, 0), (2, 1)];
        assert!(near(landing(&two, None, 1, Zone::Right), [1. / 3., 0., 1. / 3., 1.]));
        assert!(near(landing(&two, None, 2, Zone::Down), [0.5, 0.5, 0.5, 0.5]));
        // The pane the tab leaves closes, so the rest grows.
        assert!(near(landing(&two, Some(1), 2, Zone::Middle), [0., 0., 1., 1.]));
        assert!(near(landing(&two, Some(1), 2, Zone::Right), [0.5, 0., 0.5, 1.]));
        // A new column beside a stacked one takes the full height.
        let stacked = [(1, 0), (2, 0), (3, 1)];
        assert!(near(landing(&stacked, None, 1, Zone::Right), [1. / 3., 0., 1. / 3., 1.]));
        assert!(near(landing(&stacked, None, 1, Zone::Down), [0., 1. / 3., 0.5, 1. / 3.]));
    }
}
