//! App-wide data and the events views use to talk to the shell.

use crate::logs_view::LOGS_TAB;
use crate::ui::*;
use api_er_core::complete::{Known, known};
use api_er_core::cookies::{Cookie, Jar};
use api_er_core::http::HttpDefaults;
use api_er_core::logs::Look;
use api_er_core::oauth::Tokens;
use api_er_core::past::Past;
use api_er_core::store::{HistoryEntry, KeptLogs, LogSet, RunEntry, Settings, Store};
use api_er_core::update::{self, Updates};
use api_er_core::vars::{Scope, merge_back, to_map};
use api_er_core::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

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
    /// Saved logs.
    LogSet(Id),
    /// A request, at its logs.
    RequestLogs(Id),
    Cookies,
    Settings,
    /// The version and where to find more, in the settings.
    About,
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
    /// Logs saved under a name, in order.
    pub log_sets: Vec<LogSet>,
    /// How the logs of each request were left, those of the Logs tab, and saved ones.
    log_looks: HashMap<Id, Look>,
    /// Everything sent since the app started, newest last.
    pub console: Vec<Rc<Exchange>>,
    pub expanded: HashSet<Id>,
    /// Cookies and tokens change while requests run, away from here. See `net_changed`.
    pub jar: Arc<Jar>,
    pub tokens: Arc<Tokens>,
    /// Their turns as last drawn, and as last saved.
    seen: (u64, u64),
    kept: (u64, u64),
    net_save: Option<Task<()>>,
    pub updates: Updates,
    /// Asking for the latest version right now, and whether the last time nobody answered.
    pub asking: bool,
    pub unanswered: bool,
}

impl EventEmitter<Go> for AppState {}

/// Console entries keep whole bodies, so cap their number and what they weigh together.
const CONSOLE_LIMIT: usize = 500;
const CONSOLE_BYTES: usize = 32 << 20;

/// Past runs to keep, and answers of each.
const RUNS: usize = 50;
const RUN_LINES: usize = 500;

pub fn init(store: Store, cx: &mut App) {
    let settings: Settings = store.load("settings");
    crate::theme::init(&settings, cx);
    let session: store::Session = store.load("session");
    cloudwatch::resume(store.load("aws"));
    let st = cx.new(|_| AppState {
        collections: store.collections(),
        environments: store.environments(),
        globals: store.load("globals"),
        history: store.load("history"),
        runs: store.load::<Vec<RunEntry>>("runs").into_iter().map(Rc::new).collect(),
        past: store.load("past"),
        scripted: HashMap::new(),
        logs: store.load("logs"),
        log_sets: store.load("log_sets"),
        log_looks: store.load("log_looks"),
        console: vec![],
        expanded: session.expanded.into_iter().collect(),
        jar: Arc::new(Jar::new(store.load("cookies"))),
        tokens: Arc::new(Tokens::new(store.load("tokens"))),
        seen: (0, 0),
        kept: (0, 0),
        net_save: None,
        updates: store.load("update"),
        asking: false,
        unanswered: false,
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
        if (s.verify_tls, &s.proxy, &s.certs) != (before.verify_tls, &before.proxy, &before.certs) {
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

    // ---- cookies, tokens and updates ----

    /// What every request is sent with.
    pub fn http(&self) -> HttpDefaults {
        HttpDefaults { jar: self.jar.clone(), tokens: self.tokens.clone(), ..self.settings.http() }
    }

    fn turns(&self) -> (u64, u64) {
        (self.jar.turn(), self.tokens.turn())
    }

    /// Something was sent or signed in: draw and save what that left. Saving waits a moment,
    /// because a run brings many answers.
    pub fn net_changed(&mut self, cx: &mut Context<Self>) {
        if self.turns() == self.seen {
            return;
        }
        self.seen = self.turns();
        cx.notify();
        self.net_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let _ = this.update(cx, |this, cx| this.save_net(cx));
        }));
    }

    /// Write cookies and tokens now, if they changed.
    pub fn save_net(&mut self, cx: &mut Context<Self>) {
        let now = self.turns();
        if now.0 != self.kept.0 {
            let r = self.store.save("cookies", &self.jar.lasting());
            self.check(r, cx);
        }
        if now.1 != self.kept.1 {
            let r = self.store.save("tokens", &self.tokens.lasting());
            self.check(r, cx);
        }
        self.kept = now;
    }

    /// Put a cookie in the jar, in place of `was`.
    pub fn put_cookie(&mut self, was: Option<&Cookie>, c: Cookie, cx: &mut Context<Self>) {
        if let Some(w) = was {
            self.jar.remove(w);
        }
        self.jar.put(c);
        self.net_changed(cx);
    }

    pub fn remove_cookie(&mut self, c: &Cookie, cx: &mut Context<Self>) {
        self.jar.remove(c);
        self.net_changed(cx);
    }

    /// Of one site, or all.
    pub fn clear_cookies(&mut self, site: Option<&str>, cx: &mut Context<Self>) {
        self.jar.clear(site);
        self.net_changed(cx);
    }

    /// Keep the sessions opened with an MFA code for the next start, where they can be sealed.
    pub fn save_aws(&mut self, cx: &mut Context<Self>) {
        if vault::SEALS {
            let r = self.store.save("aws", &cloudwatch::sessions());
            self.check(r, cx);
        }
        cx.notify();
    }

    fn save_updates(&mut self, cx: &mut Context<Self>) {
        let r = self.store.save("update", &self.updates);
        self.check(r, cx);
        cx.notify();
    }

    /// Ask for the latest version if that is wanted and due. No answer is no trouble: tomorrow
    /// is another day.
    pub fn look_for_update(&mut self, cx: &mut Context<Self>) {
        if self.settings.updates && self.updates.is_due() {
            self.ask_for_update(cx);
        }
    }

    /// Ask now, wanted or not: someone pressed the button.
    pub fn ask_for_update(&mut self, cx: &mut Context<Self>) {
        if self.asking {
            return;
        }
        self.asking = true;
        self.updates.asked = Some(chrono::Local::now());
        self.save_updates(cx);
        let proxy = self.settings.proxy.clone();
        let task = RT.spawn(async move { update::latest(&proxy).await });
        cx.spawn(async move |this, cx| {
            let v = task.await.ok().and_then(Result::ok);
            let _ = this.update(cx, |this, cx| {
                this.asking = false;
                this.unanswered = v.is_none();
                if let Some(v) = v {
                    this.updates.latest = v;
                }
                this.save_updates(cx);
            });
        })
        .detach();
    }

    /// The notice was closed: it comes back for the next version.
    pub fn close_update(&mut self, cx: &mut Context<Self>) {
        self.updates.closed = self.updates.latest.clone();
        self.save_updates(cx);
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

    /// The folder to put something in that was dropped on `id`, which can be a request.
    pub fn folder_at(&self, id: &str) -> Option<Id> {
        let c = self.collection_of(id)?;
        match c.find(id) {
            Some(_) => c.path_to(id)?.last().map(|f| f.id.clone()),
            None => Some(id.to_owned()),
        }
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

    pub fn log_set(&self, id: &str) -> Option<&LogSet> {
        self.log_sets.iter().find(|s| s.id == id)
    }

    /// Adds it, or changes the one that has its id.
    pub fn save_log_set(&mut self, set: LogSet, cx: &mut Context<Self>) {
        self.log_sets.retain(|s| s.id != set.id);
        self.log_sets.push(set);
        self.log_sets.sort_by_key(|s| s.name.to_lowercase());
        let r = self.store.save("log_sets", &self.log_sets);
        self.check(r, cx);
        cx.notify();
    }

    pub fn remove_log_set(&mut self, id: &str, cx: &mut Context<Self>) {
        self.log_sets.retain(|s| s.id != id);
        let r = self.store.save("log_sets", &self.log_sets);
        self.check(r, cx);
        self.save_log_look(id, Look::default(), cx);
        cx.emit(Go::Refresh);
        cx.notify();
    }

    pub fn log_look(&self, of: &str) -> Look {
        self.log_looks.get(of).cloned().unwrap_or_default()
    }

    pub fn save_log_look(&mut self, of: &str, look: Look, cx: &mut Context<Self>) {
        if self.log_look(of) == look {
            return;
        }
        if look == Look::default() {
            self.log_looks.remove(of);
        } else {
            self.log_looks.insert(of.into(), look);
        }
        let r = self.store.save("log_looks", &self.log_looks);
        self.check(r, cx);
    }

    /// Variables visible to a request or folder.
    pub fn scope(&self, id: &str) -> Scope {
        Scope {
            globals: to_map(&self.globals),
            collection: self.collection_of(id).map(|c| to_map(&c.vars)).unwrap_or_default(),
            env: self.active_env().map(|e| to_map(&e.vars)).unwrap_or_default(),
            env_name: self.active_env().map(|e| e.name.clone()).unwrap_or_default(),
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
        let weight = |x: &Exchange| x.response.as_ref().map_or(0, |r| r.body.len()) + x.sent.body.len();
        let mut all = 0;
        // The newest stay, and the last one whatever its size.
        let keep = self.console.iter().rev().take(CONSOLE_LIMIT).take_while(|x| {
            let first = all == 0;
            all += weight(x).max(1);
            first || all <= CONSOLE_BYTES
        });
        let extra = self.console.len() - keep.count();
        self.console.drain(..extra);
        self.net_changed(cx);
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
        self.net_changed(cx);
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
        for KeptLogs { set, look } in i.logs {
            let same = |s: &LogSet| s.name == set.name && s.logs == set.logs && self.log_look(&s.id) == look;
            // Bringing in the same file twice changes nothing.
            if !self.log_sets.iter().any(same) {
                let id = new_id();
                self.save_log_look(&id, look, cx);
                self.save_log_set(LogSet { id, ..set }, cx);
            }
        }
    }

    /// The saved logs, and those of the Logs tab, to take elsewhere.
    pub fn kept_logs(&self) -> Vec<KeptLogs> {
        let tab = LogSet { id: LOGS_TAB.into(), name: "Logs".into(), logs: self.logs.clone() };
        let tab = Some(tab).into_iter().filter(|t| !t.logs.is_empty());
        let all = self.log_sets.iter().cloned().chain(tab);
        all.map(|set| KeptLogs { look: self.log_look(&set.id), set }).collect()
    }
}
