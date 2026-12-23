//! App-wide data and the events views use to talk to the shell.

use crate::ui::*;
use api_er_core::complete::{Known, known};
use api_er_core::past::Past;
use api_er_core::store::{HistoryEntry, RunEntry, Settings, Store};
use api_er_core::vars::{Scope, merge_back, to_map};
use api_er_core::*;
use std::collections::{HashMap, HashSet};

struct Handle(Entity<AppState>);
impl Global for Handle {}

pub fn state(cx: &App) -> Entity<AppState> {
    cx.global::<Handle>().0.clone()
}

pub fn settings(cx: &App) -> &Settings {
    &cx.global::<Handle>().0.read(cx).settings
}

/// Things only the shell can do, because it owns tabs and dialogs.
#[derive(Clone, Debug)]
pub enum Go {
    Request(Box<Request>),
    /// Request id, example id.
    Example(Id, Id),
    Folder(Id),
    Environment(Id),
    Globals,
    /// Run this collection or folder. `None` shows the list to pick from.
    Runner(Option<Id>),
    Logs,
    Settings,
    Import,
    Export,
    Wizard,
    /// A request was saved, renamed or removed somewhere else.
    Refresh,
    Error(String),
}

pub struct AppState {
    pub store: Store,
    pub settings: Settings,
    pub collections: Vec<Collection>,
    pub environments: Vec<Environment>,
    pub globals: Vec<Var>,
    pub history: Vec<HistoryEntry>,
    /// What the runner did, newest first.
    pub runs: Vec<Rc<RunEntry>>,
    /// Values sent before, to pick again.
    pub past: Past,
    /// Variables as scripts left them, by name. They are not worth offering again.
    scripted: HashMap<String, String>,
    pub logs: Vec<LogSource>,
    /// Everything sent since the app started, newest last.
    pub console: Vec<Rc<Exchange>>,
    pub expanded: HashSet<Id>,
}

impl EventEmitter<Go> for AppState {}

/// Console entries keep whole bodies, so cap them.
const CONSOLE_LIMIT: usize = 500;

/// Past runs to keep, and answers of each.
const RUNS: usize = 50;
const RUN_LINES: usize = 500;

pub fn init(store: Store, cx: &mut App) {
    let settings: Settings = store.load("settings");
    crate::theme::init(&settings, cx);
    let session: store::Session = store.load("session");
    let st = cx.new(|_| AppState {
        collections: store.collections(),
        environments: store.environments(),
        globals: store.load("globals"),
        history: store.load("history"),
        runs: store.load::<Vec<RunEntry>>("runs").into_iter().map(Rc::new).collect(),
        past: store.load("past"),
        scripted: HashMap::new(),
        logs: store.load("logs"),
        console: vec![],
        expanded: session.expanded.into_iter().collect(),
        settings,
        store,
    });
    cx.set_global(Handle(st));
}

impl AppState {
    pub fn go(&mut self, g: Go, cx: &mut Context<Self>) {
        cx.emit(g);
    }

    fn check(&mut self, r: anyhow::Result<()>, cx: &mut Context<Self>) {
        if let Err(e) = r {
            cx.emit(Go::Error(format!("{e:#}")));
        }
    }

    // ---- settings ----

    /// The names' share of all tables of a kind. Not saved yet: a drag sets it many times a second.
    pub fn size_names(&mut self, vars: bool, to: f32, cx: &mut Context<Self>) {
        let s = &mut self.settings;
        *(if vars { &mut s.vars_names } else { &mut s.pair_names }) = to.clamp(0.12, 0.75);
        cx.notify();
    }

    pub fn save_settings(&mut self, cx: &mut Context<Self>) {
        let r = self.store.save("settings", &self.settings);
        self.check(r, cx);
    }

    pub fn edit_settings(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Settings)) {
        let before = self.settings.clone();
        f(&mut self.settings);
        let s = self.settings.clone();
        if s == before {
            return;
        }
        let r = self.store.save("settings", &s);
        self.check(r, cx);
        if (s.verify_tls, &s.proxy) != (before.verify_tls, &before.proxy) {
            api_er_core::http::reset_clients();
        }
        let looks = |s: &Settings| {
            let sizes = (s.scale.to_bits(), s.code_size.to_bits());
            (s.look, s.accent.clone(), s.base.clone(), s.frosted, sizes, s.animations)
        };
        if looks(&s) != looks(&before) {
            cx.defer(move |cx| crate::theme::apply(&s, cx));
        }
        cx.notify();
    }

    // ---- collections ----

    pub fn collection_of(&self, id: &str) -> Option<&Collection> {
        self.collections.iter().find(|c| c.root.id == id || c.path_to(id).is_some())
    }

    fn index_of(&self, id: &str) -> Option<usize> {
        self.collections.iter().position(|c| c.root.id == id || c.path_to(id).is_some())
    }

    pub fn saved(&self, id: &str) -> Option<&Request> {
        self.collections.iter().find_map(|c| c.find(id))
    }

    /// Change the collection that holds `id` and save it.
    pub fn edit_collection<R>(
        &mut self,
        id: &str,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Collection) -> R,
    ) -> Option<R> {
        let ix = self.index_of(id)?;
        let out = f(&mut self.collections[ix]);
        let r = self.store.save_collection(&self.collections[ix]);
        self.check(r, cx);
        cx.notify();
        Some(out)
    }

    pub fn add_collection(&mut self, c: Collection, cx: &mut Context<Self>) {
        let r = self.store.save_collection(&c);
        self.check(r, cx);
        self.expanded.insert(c.root.id.clone());
        self.collections.push(c);
        self.collections.sort_by_key(|c| c.root.name.to_lowercase());
        cx.notify();
    }

    /// Add to a folder or collection.
    pub fn add_item(&mut self, parent: &str, item: Item, cx: &mut Context<Self>) {
        self.expanded.insert(parent.to_owned());
        self.edit_collection(parent, cx, |c| {
            if let Some(f) = c.folder_mut(parent) {
                f.items.push(item);
            }
        });
    }

    pub fn save_request(&mut self, r: &Request, cx: &mut Context<Self>) -> bool {
        self.edit_collection(&r.id, cx, |c| c.find_mut(&r.id).map(|slot| *slot = r.clone()).is_some())
            .unwrap_or(false)
    }

    pub fn rename(&mut self, id: &str, name: String, cx: &mut Context<Self>) {
        self.edit_collection(id, cx, |c| {
            if let Some(r) = c.find_mut(id) {
                r.name = name;
            } else if let Some(f) = c.folder_mut(id) {
                f.name = name;
            }
        });
        cx.emit(Go::Refresh);
    }

    pub fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(ix) = self.collections.iter().position(|c| c.root.id == id) {
            self.collections.remove(ix);
            let r = self.store.trash("collections", id);
            self.check(r, cx);
            cx.notify();
        } else {
            self.edit_collection(id, cx, |c| c.take(id));
        }
        cx.emit(Go::Refresh);
    }

    pub fn duplicate(&mut self, id: &str, cx: &mut Context<Self>) {
        self.edit_collection(id, cx, |c| {
            let siblings = c.path_to(id).and_then(|p| p.last().map(|f| f.items.clone()));
            let found = siblings.into_iter().flatten().find(|i| i.id() == id);
            if let Some(mut copy) = found.map(|i| i.duplicate()) {
                match &mut copy {
                    Item::Folder(f) => f.name += " copy",
                    Item::Request(r) => r.name += " copy",
                }
                let _ = c.insert_after(id, copy);
            }
        });
    }

    /// Drag and drop in the tree: onto a folder goes inside, onto a request goes after it.
    pub fn move_item(&mut self, id: &str, target: &str, cx: &mut Context<Self>) {
        if id == target || self.collections.iter().any(|c| c.root.id == id) {
            return;
        }
        let Some(from) = self.index_of(id) else { return };
        let Some(to) = self.index_of(target) else { return };
        // Not into itself.
        let inside = self.collections[to].path_to(target).is_some_and(|p| p.iter().any(|f| f.id == id));
        if inside {
            return;
        }
        let Some(item) = self.collections[from].take(id) else { return };
        let c = &mut self.collections[to];
        if let Some(f) = c.folder_mut(target) {
            f.items.push(item);
            self.expanded.insert(target.to_owned());
        } else {
            let _ = c.insert_after(target, item);
        }
        for ix in [from, to] {
            let r = self.store.save_collection(&self.collections[ix]);
            self.check(r, cx);
        }
        cx.emit(Go::Refresh);
        cx.notify();
    }

    // ---- environments and variables ----

    pub fn active_env(&self) -> Option<&Environment> {
        let id = self.settings.active_env.as_ref()?;
        self.environments.iter().find(|e| e.id == *id)
    }

    pub fn save_environment(&mut self, e: Environment, cx: &mut Context<Self>) {
        let r = self.store.save_environment(&e);
        self.check(r, cx);
        match self.environments.iter_mut().find(|x| x.id == e.id) {
            Some(x) => *x = e,
            None => self.environments.push(e),
        }
        self.environments.sort_by_key(|e| e.name.to_lowercase());
        cx.notify();
    }

    pub fn remove_environment(&mut self, id: &str, cx: &mut Context<Self>) {
        self.environments.retain(|e| e.id != id);
        let r = self.store.trash("environments", id);
        self.check(r, cx);
        if self.settings.active_env.as_deref() == Some(id) {
            self.edit_settings(cx, |s| s.active_env = None);
        }
        cx.emit(Go::Refresh);
        cx.notify();
    }

    pub fn save_globals(&mut self, v: Vec<Var>, cx: &mut Context<Self>) {
        self.globals = v;
        let r = self.store.save("globals", &self.globals);
        self.check(r, cx);
        cx.notify();
    }

    pub fn save_logs(&mut self, v: Vec<LogSource>, cx: &mut Context<Self>) {
        self.logs = v;
        let r = self.store.save("logs", &self.logs);
        self.check(r, cx);
    }

    /// Variables visible to a request or folder.
    pub fn scope(&self, id: &str) -> Scope {
        Scope {
            globals: to_map(&self.globals),
            collection: self.collection_of(id).map(|c| to_map(&c.vars)).unwrap_or_default(),
            env: self.active_env().map(|e| to_map(&e.vars)).unwrap_or_default(),
            ..Default::default()
        }
    }

    /// The same variables, for suggestions.
    pub fn known(&self, id: &str) -> Vec<Known> {
        let env = self.active_env().map(|e| e.vars.as_slice()).unwrap_or_default();
        let collection = self.collection_of(id).map(|c| c.vars.as_slice()).unwrap_or_default();
        known(&[("environment", env), ("collection", collection), ("global", &self.globals)])
    }

    /// Keep variables a script changed.
    pub fn apply_scope(&mut self, id: &str, before: &Scope, after: &Scope, cx: &mut Context<Self>) {
        let maps = [
            (&before.globals, &after.globals),
            (&before.env, &after.env),
            (&before.collection, &after.collection),
        ];
        for (was, is) in maps {
            let new = is.iter().filter(|(k, v)| was.get(*k) != Some(*v));
            self.scripted.extend(new.map(|(k, v)| (k.to_string(), v.to_string())));
        }
        let mut g = self.globals.clone();
        if merge_back(&mut g, &before.globals, &after.globals) {
            self.save_globals(g, cx);
        }
        if let Some(mut e) = self.active_env().cloned()
            && merge_back(&mut e.vars, &before.env, &after.env)
        {
            self.save_environment(e, cx);
        }
        if before.collection != after.collection {
            self.edit_collection(id, cx, |c| merge_back(&mut c.vars, &before.collection, &after.collection));
        }
    }

    // ---- results ----

    pub fn record(&mut self, x: Rc<Exchange>, request: Option<&Request>, cx: &mut Context<Self>) {
        if let Some(r) = request {
            self.history.insert(
                0,
                HistoryEntry {
                    at: x.at,
                    status: x.status(),
                    ok: x.ok(),
                    ms: x.timing.total_ms,
                    request: Request { examples: vec![], ..r.clone() },
                },
            );
            self.history.truncate(self.settings.history_limit);
            let r = self.store.save("history", &self.history);
            self.check(r, cx);
        }
        self.console.push(x);
        let extra = self.console.len().saturating_sub(CONSOLE_LIMIT);
        self.console.drain(..extra);
        cx.notify();
    }

    /// Remember what is about to be sent, and the variables in use.
    pub fn note_past<'a>(
        &mut self,
        id: &str,
        requests: impl IntoIterator<Item = &'a Request>,
        cx: &mut Context<Self>,
    ) {
        if !self.settings.past_values {
            return;
        }
        let mut past = std::mem::take(&mut self.past);
        let mut new = false;
        for r in requests {
            new |= past.note_request(r);
        }
        let env = self.active_env().map(|e| e.vars.as_slice()).unwrap_or_default();
        let collection = self.collection_of(id).map(|c| c.vars.as_slice()).unwrap_or_default();
        for vars in [&self.globals, collection, env] {
            new |= past.note_vars(vars, |v| self.scripted.get(&v.key) == Some(&v.value));
        }
        self.past = past;
        if new {
            self.save_past(cx);
        }
    }

    /// Forget one value of a name, or everything.
    pub fn forget_past(&mut self, one: Option<(&str, &str)>, cx: &mut Context<Self>) {
        match one {
            Some((name, value)) => self.past.forget(name, value),
            None => self.past = Past::default(),
        }
        self.save_past(cx);
    }

    fn save_past(&mut self, cx: &mut Context<Self>) {
        let r = self.store.save("past", &self.past);
        self.check(r, cx);
        cx.notify();
    }

    fn save_runs(&mut self, cx: &mut Context<Self>) {
        let runs: Vec<&RunEntry> = self.runs.iter().map(|r| &**r).collect();
        let r = self.store.save("runs", &runs);
        self.check(r, cx);
        cx.notify();
    }

    pub fn record_run(&mut self, mut run: RunEntry, cx: &mut Context<Self>) {
        run.lines.truncate(RUN_LINES);
        run.requests.iter_mut().for_each(|r| r.examples.clear());
        self.runs.insert(0, Rc::new(run));
        self.runs.truncate(RUNS.min(self.settings.history_limit));
        self.save_runs(cx);
    }

    pub fn clear_history(&mut self, cx: &mut Context<Self>) {
        self.history.clear();
        let r = self.store.save("history", &self.history);
        self.check(r, cx);
        self.runs.clear();
        self.save_runs(cx);
        cx.notify();
    }

    pub fn absorb(&mut self, i: postman::Imported, cx: &mut Context<Self>) {
        for c in i.collections {
            self.add_collection(c, cx);
        }
        let first = self.environments.is_empty();
        for e in i.environments {
            self.save_environment(e, cx);
        }
        if first && let Some(e) = self.environments.first() {
            let id = e.id.clone();
            self.edit_settings(cx, |s| s.active_env = Some(id));
        }
        if !i.globals.is_empty() {
            let mut g = self.globals.clone();
            for v in i.globals {
                match g.iter_mut().find(|x| x.key == v.key) {
                    Some(x) => *x = v,
                    None => g.push(v),
                }
            }
            self.save_globals(g, cx);
        }
    }
}
