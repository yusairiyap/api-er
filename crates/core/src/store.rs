//! Everything api-er remembers, as readable JSON files in one folder.
//!
//! ```text
//! settings.json  session.json  globals.json  history.json  runs.json  logs.json
//! cookies.json  tokens.json  update.json
//! collections/<id>.json   environments/<id>.json
//! ```

use crate::certs::ClientCert;
use crate::http::HttpDefaults;
use crate::logs::Every;
use crate::vault::Vault;
use crate::*;
use anyhow::{Context as _, Result};
use serde::de::DeserializeOwned;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    #[default]
    System,
    Light,
    Dark,
}

/// What a click on a line of a log does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LineClick {
    /// Nothing but selecting text.
    Select,
    /// Opens it where it is.
    #[default]
    Open,
    Popup,
}

/// Simple hides tools, it never disables data: switching back shows everything again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Simple,
    Power,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tools {
    pub scripts: bool,
    pub runner: bool,
    pub load: bool,
    pub logs: bool,
    pub telnet: bool,
    pub panes: bool,
    pub console: bool,
    pub history: bool,
    pub examples: bool,
    pub request_options: bool,
    pub cookies: bool,
}

impl Default for Tools {
    fn default() -> Self {
        Self::preset(Mode::Simple)
    }
}

impl Tools {
    pub fn preset(m: Mode) -> Self {
        let p = m == Mode::Power;
        Self {
            scripts: p,
            runner: true,
            load: p,
            logs: p,
            telnet: p,
            panes: p,
            console: p,
            history: true,
            examples: true,
            request_options: p,
            cookies: p,
        }
    }
}

/// Shares of a split, by its name. They add up to 1.
pub type Splits = BTreeMap<String, Vec<f32>>;

/// What was dragged to another size. Anything else keeps its usual one.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaneSizes {
    /// In pixels, as these stay the same when the window changes.
    pub sidebar: Option<f32>,
    pub vars: Option<f32>,
    pub console: Option<f32>,
    pub splits: Splits,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub onboarded: bool,
    pub look: Look,
    /// Accent name from the app's palette, or `#rrggbb`.
    pub accent: String,
    /// What the greys lean towards: a name from the app's palette, or `#rrggbb`.
    pub base: String,
    /// What is behind the window shows through its frame, blurred.
    pub frosted: bool,
    /// 1.0 is 100%.
    pub scale: f32,
    pub code_size: f32,
    /// How many times further the wheel goes than Windows asks for.
    pub wheel: f32,
    pub animations: bool,
    /// Text that does not fit its field moves with the pointer over it.
    pub glide: bool,
    pub mode: Mode,
    pub tools: Tools,
    pub wrap_lines: bool,
    pub side_by_side: bool,
    pub verify_tls: bool,
    pub follow_redirects: bool,
    pub timeout_ms: u64,
    pub proxy: String,
    /// Who we are to servers that ask for a certificate.
    pub certs: Vec<ClientCert>,
    /// Ask GitHub once a day whether there is a newer api-er.
    pub updates: bool,
    pub history_limit: usize,
    /// How often the logs look for new lines.
    pub log_every: Every,
    pub log_click: LineClick,
    /// Words that make a log line an error or a warning, split by commas. Empty for the usual ones.
    pub error_words: String,
    pub warn_words: String,
    /// Offer values sent before in the fields for headers and variables.
    pub past_values: bool,
    pub redact_logs: bool,
    /// The eye beside each variable that makes it a secret. Secrets always have theirs.
    pub secret_buttons: bool,
    /// Closing the window hides it, and an icon beside the clock brings it back.
    pub tray: bool,
    /// What api-er takes of processor and memory, in the status bar.
    pub usage: bool,
    /// Sending one request many times: the first one wakes the server up and is not counted.
    pub warm_up: bool,
    pub active_env: Option<Id>,
    pub sidebar_open: bool,
    /// The variables pane on the right.
    pub vars_open: bool,
    /// How much of a table's width the names take: variables, and everything else.
    pub vars_names: f32,
    pub pair_names: f32,
    pub panes: PaneSizes,
}

impl Default for Settings {
    fn default() -> Self {
        let d = HttpDefaults::default();
        Self {
            onboarded: false,
            look: Look::System,
            accent: "Lagoon".into(),
            base: "Slate".into(),
            frosted: false,
            scale: 1.0,
            code_size: 13.0,
            wheel: 2.0,
            animations: true,
            glide: true,
            mode: Mode::Simple,
            tools: Tools::default(),
            wrap_lines: true,
            side_by_side: false,
            verify_tls: d.verify_tls,
            follow_redirects: d.follow_redirects,
            timeout_ms: d.timeout_ms,
            proxy: d.proxy,
            certs: vec![],
            updates: true,
            history_limit: 200,
            log_every: Every::Usual,
            log_click: LineClick::default(),
            error_words: String::new(),
            warn_words: String::new(),
            past_values: true,
            redact_logs: true,
            secret_buttons: false,
            tray: false,
            usage: false,
            warm_up: false,
            active_env: None,
            sidebar_open: true,
            vars_open: false,
            vars_names: Self::NAMES,
            pair_names: Self::NAMES,
            panes: PaneSizes::default(),
        }
    }
}

impl Settings {
    /// The usual share of a table for its names.
    pub const NAMES: f32 = 0.34;

    /// Cookies and tokens are not settings, so whoever has them adds them.
    pub fn http(&self) -> HttpDefaults {
        HttpDefaults {
            verify_tls: self.verify_tls,
            follow_redirects: self.follow_redirects,
            timeout_ms: self.timeout_ms,
            proxy: self.proxy.clone(),
            certs: self.certs.clone().into(),
            ..Default::default()
        }
    }
}

/// Logs saved under a name. How they are left, filter and all, is kept like that of a request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LogSet {
    pub id: Id,
    pub name: String,
    pub logs: Vec<LogSource>,
}

/// The same with how they were left, for an export.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeptLogs {
    #[serde(flatten)]
    pub set: LogSet,
    #[serde(default)]
    pub look: crate::logs::Look,
}

/// What a tab shows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Page {
    #[default]
    Request,
    Folder(Id),
    /// `None` for the globals.
    Environment(Option<Id>),
    Runner(Id),
    Logs,
    /// Saved logs.
    LogSet(Id),
    Cookies,
    Settings,
}

/// An open tab. Unsaved edits are part of it, so closing the app loses nothing.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TabState {
    pub page: Page,
    /// The draft, for `Page::Request`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request: Option<Request>,
    pub pinned: bool,
    pub dirty: bool,
    /// The section of the request that was in front, once someone picked one.
    pub section: String,
    /// For `Page::Runner`: the requests in the order they run, if someone changed it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<Id>,
    /// Its group, as a place in the pane's `groups`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<usize>,
}

/// Tabs side by side under one name.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupState {
    pub name: String,
    /// Which of the chart colours it has.
    pub hue: usize,
    /// Only its name shows.
    pub folded: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PaneState {
    pub tabs: Vec<TabState>,
    pub active: usize,
    /// Panes with the same column are stacked.
    #[serde(default)]
    pub column: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<GroupState>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Session {
    pub panes: Vec<PaneState>,
    /// The pane in use.
    #[serde(default)]
    pub at: usize,
    #[serde(default)]
    pub expanded: Vec<Id>,
    /// How the panes share the space: `columns`, and `rows-<column>`.
    #[serde(default)]
    pub splits: Splits,
}

/// A past request, small enough to keep a few hundred of.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub at: chrono::DateTime<chrono::Local>,
    pub status: u16,
    pub ok: bool,
    pub ms: f64,
    pub request: Request,
}

/// A past run of the runner.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunEntry {
    pub id: Id,
    pub at: chrono::DateTime<chrono::Local>,
    /// What was run: a collection, a folder or a request.
    pub folder: Id,
    pub name: String,
    /// A load test. Its lines are the averages of each request.
    #[serde(default)]
    pub load: bool,
    pub sent: usize,
    pub failed: usize,
    #[serde(default)]
    pub average_ms: Option<f64>,
    /// The requests as they were, once each.
    pub requests: Vec<Request>,
    pub lines: Vec<RunLine>,
}

/// One answer of a run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunLine {
    /// Its place in `requests`.
    pub item: usize,
    pub status: u16,
    pub ok: bool,
    pub ms: f64,
}

#[derive(Clone)]
pub struct Store {
    dir: PathBuf,
    vault: Arc<Vault>,
}

/// Ids become file names, so anything unusual (from an imported file) is replaced.
fn safe(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect()
}

impl Store {
    /// `API_ER_HOME`, else a `data` folder beside the exe (portable), else the user profile.
    pub fn default_dir() -> PathBuf {
        if let Some(d) = std::env::var_os("API_ER_HOME") {
            return d.into();
        }
        if let Some(d) = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join("data")))
            && d.is_dir()
        {
            return d;
        }
        let base = std::env::var_os("APPDATA")
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
            .map(PathBuf::from)
            .or_else(|| std::env::home_dir().map(|h| h.join(".config")));
        base.unwrap_or_default().join("api-er")
    }

    pub fn open(dir: impl Into<PathBuf>) -> Result<Self> {
        let dir = dir.into();
        for d in ["collections", "environments"] {
            std::fs::create_dir_all(dir.join(d))
                .with_context(|| format!("Cannot create {}", dir.display()))?;
        }
        let s = Self { dir, vault: Arc::default() };
        if cfg!(windows) {
            s.lock_trash();
        }
        Ok(s)
    }

    /// How many secrets were sealed by another Windows account and cannot be read here.
    pub fn shut_secrets(&self) -> usize {
        self.vault.shut()
    }

    /// What was thrown away before secrets were sealed still has them as text.
    fn lock_trash(&self) {
        for f in std::fs::read_dir(self.dir.join("trash")).into_iter().flatten().flatten() {
            if f.path().extension().is_some_and(|x| x == "json") {
                self.read::<serde_json::Value>(&f.path());
            }
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Load `<name>.json`. A damaged file is set aside as `.bad`, never overwritten.
    pub fn load<T: DeserializeOwned + Default>(&self, name: &str) -> T {
        self.read(&self.dir.join(format!("{name}.json"))).unwrap_or_default()
    }

    pub fn save<T: Serialize>(&self, name: &str, v: &T) -> Result<()> {
        self.write(&self.dir.join(format!("{name}.json")), v)
    }

    pub fn collections(&self) -> Vec<Collection> {
        let mut v: Vec<Collection> = self.all("collections");
        v.sort_by_key(|c| c.root.name.to_lowercase());
        v
    }

    pub fn environments(&self) -> Vec<Environment> {
        let mut v: Vec<Environment> = self.all("environments");
        v.sort_by_key(|e| e.name.to_lowercase());
        v
    }

    fn all<T: DeserializeOwned>(&self, sub: &str) -> Vec<T> {
        let dir = std::fs::read_dir(self.dir.join(sub)).into_iter().flatten().flatten();
        dir.map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .filter_map(|p| self.read(&p))
            .collect()
    }

    pub fn save_collection(&self, c: &Collection) -> Result<()> {
        self.write(&self.dir.join("collections").join(format!("{}.json", safe(&c.root.id))), c)
    }

    pub fn save_environment(&self, e: &Environment) -> Result<()> {
        self.write(&self.dir.join("environments").join(format!("{}.json", safe(&e.id))), e)
    }

    /// Deleted items move to `trash/` so a wrong click can be undone by hand.
    pub fn trash(&self, sub: &str, id: &str) -> Result<()> {
        let name = format!("{}.json", safe(id));
        let bin = self.dir.join("trash");
        std::fs::create_dir_all(&bin)?;
        std::fs::rename(self.dir.join(sub).join(&name), bin.join(format!("{sub}-{name}")))?;
        Ok(())
    }

    fn read<T: DeserializeOwned>(&self, p: &Path) -> Option<T> {
        let bytes = std::fs::read(p).ok()?;
        let read = || -> serde_json::Result<_> {
            let mut v: serde_json::Value = serde_json::from_slice(&bytes)?;
            // Older versions wrote secrets as they are. Such a file is written again right away.
            let old = self.vault.open(&mut v).then(|| v.clone());
            Ok((serde_json::from_value(v)?, old))
        };
        match read() {
            Ok((v, old)) => {
                if let Some(Err(e)) = old.map(|v| self.write(p, &v)) {
                    eprintln!("api-er: {e:#}");
                }
                Some(v)
            }
            Err(e) => {
                eprintln!("api-er: {} is damaged ({e}), kept as .bad", p.display());
                let _ = std::fs::rename(p, p.with_extension("bad"));
                None
            }
        }
    }

    /// Write beside the target, then swap, so a crash never leaves half a file.
    fn write<T: Serialize>(&self, p: &Path, v: &T) -> Result<()> {
        let mut v = serde_json::to_value(v)?;
        self.vault.seal(&mut v)?;
        let tmp = p.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&v)?)
            .with_context(|| format!("Cannot write {}", p.display()))?;
        std::fs::rename(&tmp, p).with_context(|| format!("Cannot write {}", p.display()))?;
        Ok(())
    }
}

use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_loads_and_survives_damage() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open(d.path()).unwrap();
        let mut c = Collection::new("A");
        c.root.id = "../evil".into();
        c.root.items.push(Item::Request(Box::default()));
        s.save_collection(&c).unwrap();
        assert_eq!(s.collections(), vec![c.clone()]);
        assert!(d.path().join("collections/___evil.json").exists());
        s.trash("collections", &c.root.id).unwrap();
        assert!(s.collections().is_empty());

        std::fs::write(d.path().join("settings.json"), "{oops").unwrap();
        assert_eq!(s.load::<Settings>("settings"), Settings::default());
        assert!(d.path().join("settings.bad").exists());
        std::fs::write(d.path().join("settings.json"), r#"{"scale":1.5}"#).unwrap();
        assert_eq!(s.load::<Settings>("settings").scale, 1.5);
    }

    /// Through real files and the real Windows call, old files and the trash included.
    #[cfg(windows)]
    #[test]
    fn no_secret_is_on_disk_as_text() {
        fn text(d: &Path) -> String {
            let files = std::fs::read_dir(d).unwrap().flatten().map(|f| f.path());
            files.map(|p| if p.is_dir() { text(&p) } else { std::fs::read_to_string(p).unwrap() }).collect()
        }
        let d = tempfile::tempdir().unwrap();
        let mut e = Environment::new("Local");
        e.vars = vec![Var::new("host", "http://a.test"), Var { secret: true, ..Var::new("pin", "hush-1") }];
        let auth = Auth::Bearer { token: "hush-2".into() };
        let r = Request { auth, url: "http://a.test/?token=hush-3".into(), ..Default::default() };
        let mut c = Collection::new("A");
        c.root.items = vec![Item::Request(Box::new(r.clone()))];
        // As an older version left them.
        for sub in ["environments", "collections", "trash"] {
            std::fs::create_dir_all(d.path().join(sub)).unwrap();
        }
        let old = |name: &str, v: serde_json::Value| {
            std::fs::write(d.path().join(name), v.to_string()).unwrap();
        };
        old(&format!("environments/{}.json", e.id), serde_json::to_value(&e).unwrap());
        old("trash/environments-x.json", serde_json::to_value(&e).unwrap());
        old(&format!("collections/{}.json", c.root.id), serde_json::to_value(&c).unwrap());

        let s = Store::open(d.path()).unwrap();
        assert_eq!((s.environments(), s.collections()), (vec![e.clone()], vec![c.clone()]));
        let tab = TabState { request: Some(r.clone()), ..Default::default() };
        let panes = vec![PaneState { tabs: vec![tab], ..Default::default() }];
        s.save("session", &Session { panes, ..Default::default() }).unwrap();
        s.save("globals", &e.vars).unwrap();
        let all = text(d.path());
        assert!(!all.contains("hush") && all.contains("http://a.test"), "{all}");

        // Another start of the app reads them all.
        let s = Store::open(d.path()).unwrap();
        assert_eq!((s.environments(), s.collections()), (vec![e.clone()], vec![c]));
        assert_eq!(s.load::<Vec<Var>>("globals"), e.vars);
        let back = s.load::<Session>("session");
        assert_eq!(back.panes[0].tabs[0].request, Some(r));
        assert_eq!(s.shut_secrets(), 0);
    }

    #[test]
    fn tabs_of_older_versions_open() {
        let r = serde_json::to_value(Request { url: "http://a".into(), ..Default::default() }).unwrap();
        let old =
            serde_json::json!({ "panes": [{ "active": 0, "tabs": [{ "request": r, "pinned": true }] }] });
        let s: Session = serde_json::from_value(old).unwrap();
        let t = &s.panes[0].tabs[0];
        assert_eq!((&t.page, t.pinned, t.dirty), (&Page::Request, true, false));
        assert_eq!(t.request.as_ref().unwrap().url, "http://a");
    }

    #[test]
    fn tree_moves() {
        let mut c = Collection::new("A");
        let (r1, r2) = (Request::default(), Request::default());
        let mut f = Folder::new("F");
        f.items.push(Item::Request(Box::new(r1.clone())));
        c.root.items.extend([Item::Folder(f), Item::Request(Box::new(r2.clone()))]);
        let it = c.take(&r1.id).unwrap();
        c.insert_after(&r2.id, it).unwrap();
        assert_eq!(c.requests(None).iter().map(|r| &r.id).collect::<Vec<_>>(), [&r2.id, &r1.id]);
        assert_eq!(c.path_to(&r1.id).unwrap().len(), 1);
    }
}
