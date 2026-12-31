//! One open request: what to send on top (or left), what came back below.

use crate::auth::AuthEditor;
use crate::kv::{Changed, Kv, KvKind, KvTable, PickWhat, pick};
use crate::logs_view::LogsView;
use crate::mood::{Mood, mood};
use crate::repeat::{Dismissed, Picked, Repeat, Turned};
use crate::response_view::ResponseView;
use crate::state::{Go, settings, state};
use crate::suggest;
use crate::ui::*;
use crate::zoom::zooms;
use api_er_core::runner::Plan;
use api_er_core::send::{Job, Progress, Stage, send};
use api_er_core::vars::{sync_params_from_url, url_with_params};
use api_er_core::*;
use gpui_kit::base::motion::{Transition, transition};
use gpui_kit::component::input::Backspace;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{h_resizable, v_resizable};

const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Section {
    Params,
    Auth,
    Headers,
    Body,
    Scripts,
    Docs,
    Options,
    Steps,
    Logs,
}

#[derive(Clone, Copy, PartialEq)]
enum BodyKind {
    None,
    Raw,
    Form,
    UrlEncoded,
    File,
    GraphQl,
}

const BODY_KINDS: [(BodyKind, &str); 6] = [
    (BodyKind::None, "None"),
    (BodyKind::Raw, "Raw"),
    (BodyKind::Form, "Form"),
    (BodyKind::UrlEncoded, "URL encoded"),
    (BodyKind::File, "File"),
    (BodyKind::GraphQl, "GraphQL"),
];

/// One message over telnet.
struct Step {
    /// The message, in parts if it is cut `by` a character.
    send: Vec<(Entity<InputState>, Subscription)>,
    /// The bytes around the message, such as STX and ETX, as written. Shown beside the fields.
    head: String,
    tail: String,
    by: Option<u8>,
    /// What someone chose to cut it by, see [`TelnetStep::parts`].
    chosen: Option<u8>,
    expect: Entity<InputState>,
    _sub: Subscription,
}

impl Step {
    fn message(&self, cx: &App) -> String {
        let parts: Vec<_> = self.send.iter().map(|p| p.0.read(cx).value().to_string()).collect();
        let parts: Vec<_> = parts.iter().map(|p| telnet::unbadged(p)).collect();
        format!("{}{}{}", self.head, telnet::join(&parts, self.by.unwrap_or(b'|')), self.tail)
    }
}

/// What the parts of a message are often cut by.
const CUTS: [u8; 11] = [5, 0x1c, 0x1d, 0x1e, 0x1f, b'\t', b'|', b',', b';', b'^', b'~'];

/// The colour in a message: variables, and bytes written as escapes or shown by name.
fn message_marks(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut all = api_er_core::vars::spans(text);
    let mut more: Vec<_> = telnet::escapes(text).into_iter().map(|e| e.0).collect();
    more.extend(telnet::spelled(text));
    all.extend(
        more.into_iter()
            .filter(|r| !all.iter().any(|v| v.start < r.end && r.start < v.end))
            .collect::<Vec<_>>(),
    );
    all.sort_by_key(|r| r.start);
    all
}

/// The draft or its saved state changed: tab titles and the session care.
pub struct DraftChanged;

pub struct RequestView {
    pub req: Request,
    pub dirty: bool,
    section: Section,
    /// Someone chose the section, so requests opened from here start there too.
    picked: bool,
    url: Entity<InputState>,
    params: Entity<KvTable>,
    headers: Entity<KvTable>,
    auth: Entity<AuthEditor>,
    body_kind: BodyKind,
    raw_lang: RawLang,
    raw: Entity<EditorState>,
    gql_vars: Entity<EditorState>,
    form: Entity<KvTable>,
    urlencoded: Entity<KvTable>,
    file: Entity<InputState>,
    pre: Entity<EditorState>,
    post: Entity<EditorState>,
    show_post: bool,
    docs: Entity<EditorState>,
    timeout: Entity<InputState>,
    steps: Vec<Step>,
    quiet: Entity<InputState>,
    logs: Option<Entity<LogsView>>,
    /// The answer the logs know about.
    followed: Option<Id>,
    response: Entity<ResponseView>,
    sending: Option<tokio::task::AbortHandle>,
    progress: Progress,
    /// The answers when it was sent many times.
    many: Option<Entity<Repeat>>,
    pub mood: (SharedString, Mood),
    /// When the request on its way was sent.
    since: std::time::Instant,
    _subs: Vec<Subscription>,
}

impl EventEmitter<DraftChanged> for RequestView {}

fn lang_id(l: RawLang) -> &'static str {
    match l {
        RawLang::Json => "json",
        RawLang::Text => "text",
        RawLang::Xml | RawLang::Html => "html",
        RawLang::JavaScript => "javascript",
    }
}

fn kvs(p: &[Param]) -> Vec<Kv> {
    p.iter().map(Kv::from).collect()
}

impl RequestView {
    pub fn new(req: Request, dirty: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut raw_lang = RawLang::Json;
        let (mut raw, mut vars, mut form, mut urlenc, mut file) =
            (String::new(), String::new(), vec![], vec![], String::new());
        let body_kind = match &req.body {
            Body::None => BodyKind::None,
            Body::Raw { text, lang } => {
                raw = text.clone();
                raw_lang = *lang;
                BodyKind::Raw
            }
            Body::GraphQl { query, variables } => {
                (raw, vars) = (query.clone(), variables.clone());
                BodyKind::GraphQl
            }
            Body::Form { fields } => {
                form = kvs(fields);
                BodyKind::Form
            }
            Body::UrlEncoded { fields } => {
                urlenc = kvs(fields);
                BodyKind::UrlEncoded
            }
            Body::File { path } => {
                file = path.clone();
                BodyKind::File
            }
        };
        let telnet = req.protocol == Protocol::Telnet;
        let url = suggest::line(
            &req.url,
            if telnet { "host:port" } else { "https://api.example.com/users, or paste cURL" },
            &req.id,
            window,
            cx,
        );
        let raw_id = if body_kind == BodyKind::GraphQl { "graphql" } else { lang_id(raw_lang) };
        let raw = suggest::text(&raw, raw_id, &req.id, window, cx);
        let gql_vars = suggest::text(&vars, "json", &req.id, window, cx);
        let pre = suggest::script(&req.scripts.pre, &req.id, window, cx);
        let post = suggest::script(&req.scripts.post, &req.id, window, cx);
        let docs = editor(&req.docs, "markdown", window, cx);
        let file = suggest::line(&file, "Path to a file", &req.id, window, cx);
        let timeout =
            input(&req.options.timeout_ms.map(|t| t.to_string()).unwrap_or_default(), "Default", window, cx);
        let quiet = input(&req.telnet.quiet_ms.to_string(), "400", window, cx);
        let params = cx.new(|cx| KvTable::new(KvKind::Plain, &req.id, kvs(&req.params), window, cx));
        let headers = cx.new(|cx| KvTable::new(KvKind::Plain, &req.id, kvs(&req.headers), window, cx));
        let form = cx.new(|cx| KvTable::new(KvKind::Form, &req.id, form, window, cx));
        let urlencoded = cx.new(|cx| KvTable::new(KvKind::Plain, &req.id, urlenc, window, cx));
        let auth = cx.new(|cx| AuthEditor::new(&req.auth, true, &req.id, window, cx));
        let response = cx.new(|cx| ResponseView::new(window, cx));

        let mut subs = vec![
            cx.subscribe_in(&url, window, Self::on_url),
            cx.subscribe_in(&params, window, |this, t, _: &Changed, w, cx| {
                this.req.params = t.read(cx).params(cx);
                let u = url_with_params(&this.req.url, &this.req.params);
                if u != this.req.url {
                    this.req.url = u.clone();
                    this.url.update(cx, |i, cx| i.set_value(u, w, cx));
                }
                this.touched(cx);
            }),
            cx.subscribe(&auth, |this, _, _: &Changed, cx| this.pull(cx)),
        ];
        for t in [&headers, &form, &urlencoded] {
            subs.push(cx.subscribe(t, |this, _, _: &Changed, cx| this.pull(cx)));
        }
        for e in [&raw, &gql_vars, &pre, &post, &docs] {
            subs.push(cx.subscribe(e, |this, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    this.pull(cx);
                }
            }));
        }
        for e in [&file, &timeout, &quiet] {
            subs.push(cx.subscribe(e, |this, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    this.pull(cx);
                }
            }));
        }
        subs.push(cx.observe(&response, |this, _, cx| this.tell_logs(cx)));
        subs.push(cx.subscribe_in(
            &response,
            window,
            |this, _, e: &crate::response_view::SaveExample, w, cx| this.save_example(e.0.clone(), w, cx),
        ));

        let section = match () {
            _ if telnet => Section::Steps,
            _ if body_kind != BodyKind::None => Section::Body,
            _ => Section::Params,
        };
        let steps = req.telnet.steps.clone();
        let mut this = Self {
            section,
            picked: false,
            dirty,
            url,
            params,
            headers,
            auth,
            body_kind,
            raw_lang,
            raw,
            gql_vars,
            form,
            urlencoded,
            file,
            show_post: !req.scripts.post.trim().is_empty() || req.scripts.pre.trim().is_empty(),
            pre,
            post,
            docs,
            timeout,
            quiet,
            steps: vec![],
            logs: None,
            followed: None,
            response,
            sending: None,
            progress: Progress::default(),
            many: None,
            mood: ("idle".into(), Mood::Idle),
            since: std::time::Instant::now(),
            _subs: subs,
            req,
        };
        this.steps = steps.iter().map(|s| this.step(s, window, cx)).collect();
        this
    }

    fn step(&self, s: &TelnetStep, window: &mut Window, cx: &mut Context<Self>) -> Step {
        let text = telnet::visible(&s.send);
        let by = s.parts.or_else(|| telnet::separator(&text)).filter(|b| *b != 0);
        let (head, body, tail) = telnet::framed(&text);
        let send = self.fields(body, by, window, cx);
        let expect = suggest::line(&s.expect, "Reply contains, or /regex/", &self.req.id, window, cx);
        let on = |this: &mut Self, _, e: &InputEvent, cx: &mut Context<Self>| {
            if matches!(e, InputEvent::Change) {
                this.pull(cx);
            }
        };
        let _sub = cx.subscribe(&expect, on);
        Step { send, head: head.into(), tail: tail.into(), by, chosen: s.parts, expect, _sub }
    }

    /// A field for each part of a message.
    fn fields(
        &self,
        text: &str,
        by: Option<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<(Entity<InputState>, Subscription)> {
        let parts = by.map_or_else(|| vec![text.to_owned()], |b| telnet::split(text, b));
        let hint = if by.is_some() { "empty" } else { "Text to send" };
        let field = |p: String| {
            let p = telnet::badged(&p);
            let e = suggest::marked_line(&p, hint, &self.req.id, message_marks, window, cx);
            let sub = cx.subscribe_in(&e, window, |this, e, ev: &InputEvent, w, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.typed(e.clone(), w, cx);
                }
            });
            (e, sub)
        };
        parts.into_iter().map(field).collect()
    }

    /// Someone typed or pasted in a message. What cuts it makes new parts at once.
    fn typed(&mut self, e: Entity<InputState>, window: &mut Window, cx: &mut Context<Self>) {
        let at = |s: &Step| s.send.iter().position(|p| p.0 == e);
        let Some((ix, part)) = self.steps.iter().enumerate().find_map(|(i, s)| Some((i, at(s)?))) else {
            return;
        };
        let raw = e.read(cx).value().to_string();
        // A name that lost a bracket goes as a whole, and control bytes get theirs.
        let written = |s: &str| telnet::unbadged(&telnet::visible(s));
        let text = written(&telnet::spell(&raw));
        let rest = &raw[e.read(cx).cursor().min(raw.len())..];
        let mut after = telnet::badged(&written(rest)).len();
        let s = &mut self.steps[ix];
        // Bytes around the whole message leave the field at either end of it.
        let (head, _, tail) = telnet::framed(&text);
        let head = if part == 0 { head } else { "" };
        let tail = if part + 1 == s.send.len() { tail } else { "" };
        let body = &text[head.len()..text.len() - tail.len()];
        after = after.saturating_sub(telnet::badged(tail).len());
        s.head.push_str(head);
        s.tail.insert_str(0, tail);
        let text = body.to_owned();
        let pasted = telnet::badged(&text) != raw;
        // Only bytes that came as they are say what cuts a message.
        if s.by.is_none() && s.chosen.is_none() && telnet::visible(&raw) != raw {
            s.by = telnet::separator(&text);
        }
        let by = s.by;
        if pasted || by.is_some_and(|b| telnet::split(&text, b).len() > 1) {
            let new = self.fields(&text, by, window, cx);
            // Go on where the caret was.
            if let Some((last, _)) = new.last() {
                last.update(cx, |i, cx| {
                    let to = i.value().len().saturating_sub(after);
                    i.set_selected_range(to..to, cx);
                });
                last.focus_handle(cx).focus(window, cx);
            }
            self.steps[ix].send.splice(part..=part, new);
        }
        self.pull(cx);
    }

    /// Cut a message by another character. 0 makes it one line, `None` what fits it.
    fn cut(&mut self, ix: usize, by: Option<u8>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.steps.get(ix) else { return };
        let (send, expect) = (s.message(cx), s.expect.read(cx).value().to_string());
        self.steps[ix] = self.step(&TelnetStep { send, expect, parts: by }, window, cx);
        self.pull(cx);
    }

    /// Put an empty part at `at`, or take the one there away.
    fn part(&mut self, ix: usize, at: usize, add: bool, window: &mut Window, cx: &mut Context<Self>) {
        let new = if add { self.fields("", self.steps[ix].by, window, cx) } else { vec![] };
        if let Some((e, _)) = new.first() {
            e.focus_handle(cx).focus(window, cx);
        }
        let to = if add { at } else { at + 1 };
        self.steps[ix].send.splice(at..to, new);
        self.pull(cx);
    }

    /// Backspace in an empty part takes it away, and goes on at the end of the one before.
    fn back_out(&mut self, ix: usize, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.steps.get(ix) else { return };
        if s.send.len() < 2 || s.send.get(at).is_none_or(|p| !p.0.read(cx).value().is_empty()) {
            return;
        }
        cx.stop_propagation();
        self.part(ix, at, false, window, cx);
        let (e, _) = &self.steps[ix].send[at.saturating_sub(1)];
        let e = e.clone();
        e.update(cx, |e, cx| {
            let end = e.value().len();
            e.set_selected_range(end..end, cx);
        });
        e.focus_handle(cx).focus(window, cx);
    }

    fn on_url(
        &mut self,
        url: &Entity<InputState>,
        e: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match e {
            InputEvent::PressEnter { .. } if !url.read(cx).value().trim_start().starts_with("curl ") => {
                self.send(window, cx)
            }
            InputEvent::PressEnter { .. } | InputEvent::Change => {
                let v = url.read(cx).value().to_string();
                // Pasted, or typed and finished with Enter. Not on every key while typing.
                let whole = matches!(e, InputEvent::PressEnter { .. }) || v.len() > self.req.url.len() + 8;
                if whole && self.req.protocol == Protocol::Http && v.trim_start().starts_with("curl ") {
                    match curl::parse(&v) {
                        Ok(mut r) => {
                            r.id = self.req.id.clone();
                            if self.req.name != "New request" {
                                r.name = self.req.name.clone();
                            }
                            r.logs = self.req.logs.clone();
                            r.follow = self.req.follow.clone();
                            *self = Self::new(r, true, window, cx);
                            toast_ok("Filled in from cURL", window, cx);
                            self.touched(cx);
                        }
                        Err(e) => toast_err(e.to_string(), window, cx),
                    }
                    return;
                }
                self.req.params = sync_params_from_url(&v, &self.req.params);
                self.req.url = v;
                let rows = kvs(&self.req.params);
                self.params.update(cx, |t, cx| t.set(rows, window, cx));
                self.touched(cx);
            }
            _ => {}
        }
    }

    /// Copy every editor into the draft.
    fn pull(&mut self, cx: &mut Context<Self>) {
        let text = |e: &Entity<EditorState>, cx: &App| e.read(cx).value().to_string();
        let line = |e: &Entity<InputState>, cx: &App| e.read(cx).value().to_string();
        self.req.headers = self.headers.read(cx).params(cx);
        self.req.auth = self.auth.read(cx).value(cx);
        self.req.scripts = Scripts { pre: text(&self.pre, cx), post: text(&self.post, cx) };
        self.req.docs = text(&self.docs, cx);
        self.req.options.timeout_ms = line(&self.timeout, cx).trim().parse().ok();
        self.req.body = match self.body_kind {
            BodyKind::None => Body::None,
            BodyKind::Raw => Body::Raw { text: text(&self.raw, cx), lang: self.raw_lang },
            BodyKind::Form => Body::Form { fields: self.form.read(cx).params(cx) },
            BodyKind::UrlEncoded => Body::UrlEncoded { fields: self.urlencoded.read(cx).params(cx) },
            BodyKind::File => Body::File { path: line(&self.file, cx) },
            BodyKind::GraphQl => {
                Body::GraphQl { query: text(&self.raw, cx), variables: text(&self.gql_vars, cx) }
            }
        };
        self.req.telnet.quiet_ms = line(&self.quiet, cx).trim().parse().unwrap_or(400);
        self.req.telnet.steps = self
            .steps
            .iter()
            .map(|s| TelnetStep { send: s.message(cx), expect: line(&s.expect, cx), parts: s.chosen })
            .collect();
        self.touched(cx);
    }

    fn touched(&mut self, cx: &mut Context<Self>) {
        let st = state(cx);
        self.dirty = st.read(cx).saved(&self.req.id).is_none_or(|s| *s != self.req);
        cx.emit(DraftChanged);
        cx.notify();
    }

    /// Something outside (rename, delete) may have changed the saved copy.
    pub fn refresh_saved(&mut self, cx: &mut Context<Self>) {
        let st = state(cx);
        if let Some(s) = st.read(cx).saved(&self.req.id) {
            self.req.name = s.name.clone();
        }
        self.touched(cx);
    }

    /// The section someone picked, as a word to save.
    pub fn picked(&self) -> Option<String> {
        self.picked.then(|| format!("{:?}", self.section))
    }

    pub fn open_section(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let all = self.sections(cx);
        if let Some(s) = all.iter().map(|s| s.0).find(|s| format!("{s:?}") == name) {
            self.section = s;
            self.picked = true;
            if s == Section::Logs {
                self.ensure_logs(window, cx);
            }
        }
    }

    pub fn url_focus(&self, cx: &App) -> FocusHandle {
        self.url.focus_handle(cx)
    }

    pub fn is_sending(&self) -> bool {
        self.sending.is_some()
    }

    pub fn is_repeating(&self, cx: &App) -> bool {
        self.repeating(cx).is_some()
    }

    fn repeating<'a>(&self, cx: &'a App) -> Option<&'a Repeat> {
        self.many.as_ref().map(|m| m.read(cx)).filter(|m| m.running)
    }

    fn note_past(&self, cx: &mut App) {
        state(cx).update(cx, |s, cx| s.note_past(&self.req.id, [&self.req], cx))
    }

    fn job(&self, cx: &App) -> Job {
        let st = state(cx);
        let s = st.read(cx);
        let inh = s.collection_of(&self.req.id).map(|c| c.inherited(&self.req.id));
        Job::new(self.req.clone(), inh.unwrap_or_default(), s.scope(&self.req.id), s.http())
    }

    pub fn send(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(h) = self.sending.take() {
            h.abort();
            self.mood = ("stopped".into(), Mood::Idle);
            cx.emit(DraftChanged);
            cx.notify();
            return;
        }
        if let Some(m) = self.repeating(cx) {
            return m.stop();
        }
        self.many = None;
        self.pull(cx);
        self.note_past(cx);
        let job = self.job(cx);
        self.progress = job.progress.clone();
        let (before, req) = (job.scope.clone(), self.req.clone());
        let task = RT.spawn(send(job));
        self.sending = Some(task.abort_handle());
        self.mood = (new_id().into(), Mood::Busy);
        self.since = std::time::Instant::now();
        cx.emit(DraftChanged);
        cx.notify();
        cx.spawn(async move |this, cx| {
            // An aborted task lands in Err and was already handled above.
            let Ok((x, after)) = task.await else { return };
            let _ = this.update(cx, |this, cx| {
                let x = Rc::new(x);
                this.sending = None;
                this.mood = (x.id.clone().into(), Mood::of(&x));
                state(cx).update(cx, |s, cx| {
                    s.apply_scope(&req.id, &before, &after, cx);
                    s.record(x.clone(), Some(&req), cx);
                });
                this.response.update(cx, |r, cx| r.show(x, cx));
                cx.emit(DraftChanged);
                cx.notify();
            });
        })
        .detach();
    }

    /// Send it `times` times, or show where to choose how often.
    fn send_many(&mut self, times: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_sending() || self.repeating(cx).is_some() {
            return;
        }
        let m = match &self.many {
            Some(m) => m.clone(),
            None => {
                let m = cx.new(|cx| Repeat::new(10, window, cx));
                self._subs.extend([
                    cx.subscribe(&m, |this, _, x: &Picked, cx| {
                        this.response.update(cx, |r, cx| r.show(x.0.clone(), cx))
                    }),
                    cx.subscribe(&m, |_, _, _: &Turned, cx| {
                        cx.emit(DraftChanged);
                        cx.notify();
                    }),
                    cx.subscribe(&m, |this, _, _: &Dismissed, cx| {
                        this.many = None;
                        cx.emit(DraftChanged);
                        cx.notify();
                    }),
                ]);
                self.many = Some(m.clone());
                m
            }
        };
        if let Some(n) = times {
            m.update(cx, |m, cx| m.set_times(n, window, cx));
        }
        self.pull(cx);
        self.note_past(cx);
        let j = self.job(cx);
        let plan = Plan { items: vec![(j.request, j.inherited)], scope: j.scope, defaults: j.defaults };
        m.update(cx, |m, cx| m.start(plan, cx));
        cx.notify();
    }

    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let req = self.req.clone();
        if state(cx).update(cx, |s, cx| s.save_request(&req, cx)) {
            self.touched(cx);
            return;
        }
        crate::save_dialog::open(cx.entity(), window, cx);
    }

    /// Store as a new item in `parent`.
    pub fn save_to(&mut self, parent: &str, name: String, cx: &mut Context<Self>) {
        self.req.name = name;
        let item = Item::Request(Box::new(self.req.clone()));
        state(cx).update(cx, |s, cx| s.add_item(parent, item, cx));
        self.touched(cx);
    }

    fn save_example(&mut self, x: Rc<Exchange>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = x.response.clone() else { return };
        let this = cx.entity();
        ask(
            "Save as example",
            &format!("{} {}", r.status, r.status_text),
            "Save",
            window,
            cx,
            move |name, w, cx| {
                this.update(cx, |this, cx| {
                    this.req.examples.push(Example {
                        id: new_id(),
                        name,
                        status: r.status,
                        status_text: r.status_text.clone(),
                        headers: r.headers.iter().map(|(k, v)| Param::new(k, v)).collect(),
                        body: r.text(),
                        method: x.sent.method.clone(),
                        url: x.sent.url.clone(),
                        request_body: x.sent.body.clone(),
                    });
                    this.save(w, cx);
                    this.touched(cx);
                })
            },
        );
    }

    pub fn show_example(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(e) = self.req.examples.iter().find(|e| e.id == id).cloned() else { return };
        let x = Exchange {
            id: e.id.clone(),
            request_id: self.req.id.clone(),
            name: e.name.clone(),
            protocol: Protocol::Http,
            at: chrono::Local::now(),
            sent: Sent { method: e.method, url: e.url, headers: vec![], body: e.request_body },
            response: Some(Response {
                status: e.status,
                status_text: e.status_text,
                headers: e.headers.into_iter().map(|p| (p.key, p.value)).collect(),
                body: e.body.into_bytes(),
                ..Default::default()
            }),
            timing: Timing::default(),
            error: None,
            tests: vec![],
            console: vec![],
            steps: vec![],
        };
        self.mood = (e.id.into(), Mood::of(&x));
        self.response.update(cx, |r, cx| r.show_example(Rc::new(x), cx));
        cx.notify();
    }

    fn format_body(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let t = self.raw.read(cx).value().to_string();
        let p = transcript::pretty(&t);
        if p != t {
            self.raw.update(cx, |e, cx| e.replace_all(p, window, cx));
            self.pull(cx);
        } else if serde_json::from_str::<serde_json::Value>(&t).is_err() {
            toast_err("This is not valid JSON, so it was left alone", window, cx);
        }
    }

    // ---- drawing ------------------------------------------------------------

    fn sections(&self, cx: &App) -> Vec<(Section, &'static str, Option<usize>)> {
        let t = settings(cx).tools;
        let r = &self.req;
        let on = |p: &[Param]| Some(p.iter().filter(|p| p.enabled).count()).filter(|n| *n > 0);
        let flag = |b: bool| b.then_some(0);
        let mut v = if r.protocol == Protocol::Telnet {
            vec![(Section::Steps, "Messages", Some(r.telnet.steps.len()).filter(|n| *n > 1))]
        } else {
            vec![
                (Section::Params, "Params", on(&r.params)),
                (Section::Auth, "Auth", flag(!matches!(r.auth, Auth::Inherit | Auth::None))),
                (Section::Headers, "Headers", on(&r.headers)),
                (Section::Body, "Body", flag(r.body != Body::None)),
            ]
        };
        if r.protocol == Protocol::Http && (t.scripts || !r.scripts.is_empty()) {
            v.push((Section::Scripts, "Scripts", flag(!r.scripts.is_empty())));
        }
        if t.logs || !r.logs.is_empty() {
            v.push((Section::Logs, "Logs", Some(r.logs.len()).filter(|n| *n > 0)));
        }
        v.push((Section::Docs, "Notes", flag(!r.docs.trim().is_empty())));
        if t.request_options || r.options != RequestOptions::default() {
            v.push((Section::Options, "Options", flag(r.options != RequestOptions::default())));
        }
        v
    }

    fn url_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let telnet = self.req.protocol == Protocol::Telnet;
        let this = cx.entity();
        let method = Button::new("method")
            .ghost()
            .child(
                h_flex()
                    .gap_1()
                    .font_weight(FontWeight::BOLD)
                    .text_color(k.method(self.req.badge()))
                    .child(self.req.badge().to_owned())
                    .when(!telnet, |d| d.child(icon(IconName::ChevronDown).xsmall())),
            )
            .disabled(telnet);
        let method = if telnet {
            method.into_any_element()
        } else {
            method
                .dropdown_menu(move |m, _, cx| {
                    let k = skin(cx);
                    let mut m = m.min_w(px(130.));
                    for name in METHODS {
                        let this = this.clone();
                        m = m.item(
                            PopupMenuItem::element(move |_, _| {
                                div().font_weight(FontWeight::BOLD).text_color(k.method(name)).child(name)
                            })
                            .on_click(move |_, _, cx| {
                                this.update(cx, |this, cx| {
                                    this.req.method = name.into();
                                    this.touched(cx);
                                })
                            }),
                        );
                    }
                    let this = this.clone();
                    m.separator().item(PopupMenuItem::new("Custom…").on_click(move |_, w, cx| {
                        let this = this.clone();
                        ask("Custom method", "", "Use", w, cx, move |v, _, cx| {
                            this.update(cx, |this, cx| {
                                this.req.method = v.to_uppercase();
                                this.touched(cx);
                            })
                        })
                    }))
                })
                .into_any_element()
        };
        let busy = self.is_sending() || self.repeating(cx).is_some();
        let this = cx.entity();
        let again = self.many.is_some();
        h_flex()
            .w_full()
            .gap_2()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h(rems(2.6))
                    .px_1()
                    .rounded(px(10.))
                    .bg(k.raised)
                    .border_1()
                    .border_color(k.border)
                    .child(method)
                    .child(div().w(px(1.)).h(rems(1.2)).mx_1().bg(k.border))
                    .child(
                        div()
                            .id("url")
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .font_family(CODE_FONT)
                            .child(suggest::field(&self.url, entry(&self.url).appearance(false), cx)),
                    ),
            )
            .child(
                Button::new("send")
                    .map(|b| if busy { b.outline() } else { b.primary() })
                    .h(rems(2.6))
                    .px_4()
                    .rounded(px(10.))
                    .icon(icon(if busy { IconName::Square } else { IconName::Send }))
                    .label(if busy { "Stop" } else { "Send" })
                    .tip("Ctrl+Enter")
                    .on_click(cx.listener(|this, _, w, cx| this.send(w, cx))),
            )
            .child(
                Button::new("many")
                    .outline()
                    .h(rems(2.6))
                    .px_2()
                    .rounded(px(10.))
                    .icon(icon(IconName::Repeat))
                    .disabled(busy)
                    .accessibility_label("Send many times")
                    .tip("Send many times")
                    .dropdown_menu(move |mut m, _, cx| {
                        let warm = settings(cx).warm_up;
                        let item = |label: String, n: Option<usize>| {
                            let this = this.clone();
                            PopupMenuItem::new(label)
                                .on_click(move |_, w, cx| this.update(cx, |t, cx| t.send_many(n, w, cx)))
                        };
                        if again {
                            m = m.item(item("Send as often as set below".into(), None)).separator();
                        }
                        for n in [5, 10, 25, 100] {
                            m = m.item(item(format!("Send {n} times"), Some(n)));
                        }
                        let this = this.clone();
                        let other = PopupMenuItem::new("Other number…").on_click(move |_, w, cx| {
                            let this = this.clone();
                            ask_for(
                                "Send how many times?",
                                "",
                                "Up to 1000",
                                "Send",
                                w,
                                cx,
                                move |v, w, cx| match v.parse::<usize>() {
                                    Ok(n) if n > 0 => this.update(cx, |t, cx| t.send_many(Some(n), w, cx)),
                                    _ => toast_err("That is not a number", w, cx),
                                },
                            )
                        });
                        let first = PopupMenuItem::new("First request is a warm-up")
                            .checked(warm)
                            .on_click(|_, _, cx| crate::settings_view::edit(cx, |s| s.warm_up ^= true));
                        m.separator().item(other).separator().item(first)
                    }),
            )
    }

    /// Under the URL: what it becomes, or which variables are missing.
    fn url_hint(&self, cx: &App) -> Option<Div> {
        if !self.req.url.contains("{{") {
            return None;
        }
        let k = skin(cx);
        let scope = state(cx).read(cx).scope(&self.req.id);
        let missing = scope.missing(&self.req.url);
        let line = h_flex().px_2().gap_1p5().text_xs().overflow_hidden().whitespace_nowrap();
        Some(if missing.is_empty() {
            line.text_color(k.muted).font_family(CODE_FONT).child(scope.resolve(&self.req.url))
        } else {
            line.text_color(k.warn)
                .child(icon(IconName::TriangleAlert).xsmall())
                .child(format!("No value for {}", missing.join(", ")))
        })
    }

    /// Over the last answer while the next one is on its way.
    fn waiting(&self, cx: &App) -> Vec<AnyElement> {
        let k = skin(cx);
        let (id, m) = self.mood.clone();
        let moves = settings(cx).animations;
        let card = v_flex()
            .items_center()
            .min_w(rems(9.))
            .px_6()
            .pt_2()
            .pb_4()
            .rounded(px(14.))
            .bg(k.surface)
            .child(mood(id, m, 5., cx))
            .children(match self.progress.stage() {
                // Worth saying: this time is not the server's.
                Stage::Preparing => Some("Scripts before it"),
                Stage::Checking => Some("Scripts after it"),
                Stage::Waiting => None,
            })
            .child(div().text_sm().text_color(k.muted).child(if moves {
                format!("{:.1} s", self.since.elapsed().as_secs_f32())
            } else {
                "Waiting for the answer".into()
            }));
        // Not in the first moments: a quick answer would only make it flash. The dash draws the frames.
        let card = div()
            .id("waiting")
            .test_support()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .child(card);
        let since = self.since.elapsed().as_secs_f32();
        let seen = if moves { ((since - 0.12) / 0.2).clamp(0., 1.) } else { 1. };
        let mut out = vec![card.opacity(seen).into_any_element()];
        if moves {
            let run = Animation::new(Duration::from_millis(1100)).repeat().with_easing(ease_in_out);
            let bar = div().absolute().h_full().w(relative(0.35)).rounded_full().bg(k.accent);
            let bar = bar.with_animation("run", run, |d, t| d.left(relative(-0.35 + 1.35 * t)));
            let line = div().absolute().top_0().left_0().right_0().h(px(2.)).overflow_hidden().child(bar);
            out.push(line.into_any_element());
        }
        out
    }

    fn section_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let cur = self.section;
        h_flex().id("sections").gap_4().px_1().overflow_x_scroll().children(
            self.sections(cx).into_iter().map(|(s, label, n)| {
                let active = s == cur;
                let el = h_flex()
                    .id(label)
                    .test_support()
                    .flex_none()
                    .gap_1()
                    .py_1p5()
                    .border_b_2()
                    .cursor_pointer()
                    .text_sm()
                    .map(|d| {
                        if active {
                            d.border_color(k.accent).font_weight(FontWeight::SEMIBOLD)
                        } else {
                            d.border_color(k.accent.opacity(0.))
                                .text_color(k.muted)
                                .hover(|d| d.text_color(k.text))
                        }
                    })
                    .child(label)
                    .when_some(n, |d, n| {
                        if n == 0 {
                            d.child(div().size(rems(0.38)).rounded_full().bg(k.accent))
                        } else {
                            d.child(div().text_xs().text_color(k.accent).child(n.to_string()))
                        }
                    })
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.section = s;
                        this.picked = true;
                        if s == Section::Logs {
                            this.ensure_logs(w, cx);
                        }
                        cx.emit(DraftChanged);
                        cx.notify();
                    }));
                if !active {
                    return el.into_any_element();
                }
                let key = SharedString::from(format!("on-{label}"));
                animate(key, 220, el, cx, move |d, t| d.border_color(k.accent.opacity(t)))
            }),
        )
    }

    /// Watching starts only once someone looks at the logs.
    fn ensure_logs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.logs.is_some() {
            return;
        }
        let v = cx.new(|cx| LogsView::new(self.req.logs.clone(), window, cx));
        self._subs.push(cx.subscribe(&v, |this, _, e: &crate::logs_view::SourcesChanged, cx| {
            this.req.logs = e.0.clone();
            this.touched(cx);
        }));
        self._subs.push(cx.subscribe(&v, |this, _, e: &crate::logs_view::FollowChanged, cx| {
            this.req.follow = e.0.clone();
            this.touched(cx);
        }));
        v.update(cx, |v, cx| {
            v.recall(&self.req.id, window, cx);
            v.beside(self.req.follow.clone(), cx);
        });
        self.followed = None;
        self.logs = Some(v);
        self.tell_logs(cx);
    }

    /// The logs show what belongs to the answer on screen.
    fn tell_logs(&mut self, cx: &mut Context<Self>) {
        let (Some(logs), Some(x)) = (&self.logs, self.response.read(cx).answer().cloned()) else { return };
        if self.followed.as_ref() != Some(&x.id) {
            self.followed = Some(x.id.clone());
            logs.update(cx, |l, cx| l.answered(x.response.as_ref(), cx));
        }
    }

    fn body_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let k = skin(cx);
        let this = cx.entity();
        let bar = h_flex().gap_2().flex_wrap().child(segmented(
            "body-kind",
            BODY_KINDS.map(|(b, n)| (b, n.into())),
            self.body_kind,
            cx,
            move |b, _, cx| {
                this.update(cx, |this, cx| {
                    this.body_kind = b;
                    let id = if b == BodyKind::GraphQl { "graphql" } else { lang_id(this.raw_lang) };
                    this.raw.update(cx, |e, cx| e.set_highlighter(id, cx));
                    this.pull(cx);
                })
            },
        ));
        let fill = |e: AnyElement| div().flex_1().min_h_0().w_full().child(e);
        let code = |e: &Entity<EditorState>, cx: &App| suggest::code(e, cx).into_any_element();
        let base = v_flex().size_full().gap_2();
        match self.body_kind {
            BodyKind::None => {
                base.child(bar).child(empty(IconName::PackageOpen, "This request has no body", cx))
            }
            BodyKind::Raw => {
                let this = cx.entity();
                let lang = Button::new("lang")
                    .ghost()
                    .small()
                    .label(self.raw_lang.label())
                    .dropdown_caret(true)
                    .dropdown_menu(move |mut m, _, _| {
                        for l in RawLang::ALL {
                            let this = this.clone();
                            m = m.item(PopupMenuItem::new(l.label()).on_click(move |_, _, cx| {
                                this.update(cx, |this, cx| {
                                    this.raw_lang = l;
                                    this.raw.update(cx, |e, cx| e.set_highlighter(lang_id(l), cx));
                                    this.pull(cx);
                                })
                            }));
                        }
                        m
                    });
                base.child(bar.child(lang).when(self.raw_lang == RawLang::Json, |d| {
                    d.child(
                        tool("format", IconName::WandSparkles, "Format JSON")
                            .on_click(cx.listener(|this, _, w, cx| this.format_body(w, cx))),
                    )
                }))
                .child(fill(code(&self.raw, cx)))
            }
            BodyKind::Form => base.child(bar).child(scroll("form", self.form.clone())),
            BodyKind::UrlEncoded => base.child(bar).child(scroll("url", self.urlencoded.clone())),
            BodyKind::File => base.child(bar).child(
                h_flex()
                    .gap_2()
                    .max_w(rems(36.))
                    .child(suggest::field(&self.file, entry(&self.file), cx))
                    .child(Button::new("choose").label("Choose file").on_click(cx.listener(
                        |this, _, w, cx| {
                            let f = this.file.clone();
                            pick(PickWhat::Files, w, cx, move |p, w, cx| {
                                if let Some(p) = p.first() {
                                    let p = p.display().to_string();
                                    f.update(cx, |f, cx| f.replace_all(p, w, cx));
                                }
                            })
                        },
                    ))),
            ),
            BodyKind::GraphQl => base.child(bar).child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .gap_2()
                    .child(div().flex_1().h_full().child(code(&self.raw, cx)))
                    .child(
                        v_flex()
                            .w(relative(0.35))
                            .h_full()
                            .child(div().text_xs().text_color(k.muted).child("Variables"))
                            .child(fill(code(&self.gql_vars, cx))),
                    ),
            ),
        }
        .into_any_element()
    }

    fn scripts_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity();
        let ed = if self.show_post { &self.post } else { &self.pre };
        let snippets: &[(&str, &str)] = if self.show_post {
            &[
                (
                    "Status is 200",
                    "pm.test(\"Status is 200\", () => {\n  pm.response.to.have.status(200);\n});\n",
                ),
                (
                    "Fast enough",
                    "pm.test(\"Under 500 ms\", () => {\n  pm.expect(pm.response.responseTime).to.be.below(500);\n});\n",
                ),
                (
                    "Check a JSON value",
                    "pm.test(\"Has the right value\", () => {\n  const body = pm.response.json();\n  pm.expect(body.status).to.eql(\"OK\");\n});\n",
                ),
                ("Save a value for later", "pm.environment.set(\"token\", pm.response.json().token);\n"),
            ]
        } else {
            &[
                ("Set a variable", "pm.environment.set(\"requestId\", Date.now().toString());\n"),
                (
                    "Add a header",
                    "pm.request.headers.upsert({ key: \"X-Request-Id\", value: \"{{$guid}}\" });\n",
                ),
                (
                    "Sign the body (HMAC)",
                    "const body = pm.request.body.raw;\nconst signature = CryptoJS.HmacSHA256(body, pm.environment.get(\"secret\")).toString();\npm.request.headers.upsert({ key: \"X-Signature\", value: signature });\n",
                ),
                (
                    "Fetch a token first",
                    "pm.sendRequest(pm.environment.get(\"url\") + \"/token\", (err, res) => {\n  pm.environment.set(\"token\", res.json().token);\n});\n",
                ),
            ]
        };
        let target = ed.clone();
        let snippets = snippets.to_vec();
        // Folder scripts run first, so an empty editor here does not mean nothing runs.
        let s = state(cx).read(cx);
        let above: Vec<(Id, String)> = s
            .collection_of(&self.req.id)
            .and_then(|c| c.path_to(&self.req.id))
            .unwrap_or_default()
            .into_iter()
            .filter(|f| !(if self.show_post { &f.scripts.post } else { &f.scripts.pre }).trim().is_empty())
            .map(|f| (f.id.clone(), f.name.clone()))
            .collect();
        let above = (!above.is_empty()).then(|| {
            h_flex().flex_wrap().gap_1().text_sm().text_color(skin(cx).muted).child("Runs first:").children(
                above.into_iter().enumerate().map(|(ix, (id, name))| {
                    Button::new(("above", ix))
                        .ghost()
                        .small()
                        .icon(icon(IconName::Folder))
                        .label(name)
                        .tip("Open to see or edit its script")
                        .on_click(move |_, _, cx| {
                            let id = id.clone();
                            state(cx).update(cx, |s, cx| s.go(Go::Folder(id), cx))
                        })
                }),
            )
        });
        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex()
                    .justify_between()
                    .child(segmented(
                        "when",
                        [(false, "Before sending".into()), (true, "After response".into())],
                        self.show_post,
                        cx,
                        move |v, _, cx| {
                            this.update(cx, |this, cx| {
                                this.show_post = v;
                                cx.notify();
                            })
                        },
                    ))
                    .child(
                        Button::new("snippets")
                            .ghost()
                            .small()
                            .icon(icon(IconName::Sparkles))
                            .label("Snippets")
                            .dropdown_menu(move |mut m, _, _| {
                                for (name, code) in snippets.clone() {
                                    let t = target.clone();
                                    m = m.item(PopupMenuItem::new(name).on_click(move |_, w, cx| {
                                        t.update(cx, |e, cx| {
                                            let old = e.value().to_string();
                                            let gap =
                                                if old.is_empty() || old.ends_with('\n') { "" } else { "\n" };
                                            e.replace_all(format!("{old}{gap}{code}"), w, cx);
                                        })
                                    }));
                                }
                                m
                            }),
                    ),
            )
            .children(above)
            .child(div().flex_1().min_h_0().child(suggest::code(ed, cx)))
            .into_any_element()
    }

    /// The bytes before or after a message, which are not typed over. Each can be taken away.
    fn frame(&self, ix: usize, head: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let k = skin(cx);
        let s = &self.steps[ix];
        let all = if head { &s.head } else { &s.tail };
        let chip = |(n, (r, b)): (usize, (std::ops::Range<usize>, u8))| {
            let id = ix * 100 + n * 2 + usize::from(!head);
            h_flex()
                .id(("frame", id))
                .flex_none()
                .gap_1()
                .pl_2()
                .pr_0p5()
                .rounded(px(7.))
                .border_1()
                .border_color(k.border)
                .font_family(CODE_FONT)
                .text_sm()
                .text_color(k.accent)
                .child(telnet::name(b))
                .child(
                    tool(("frame-drop", id), IconName::X, "Remove this byte")
                        .xsmall()
                        .on_click(cx.listener(move |this, _, _, cx| this.unframe(ix, head, r.clone(), cx))),
                )
                .test_support()
                .into_any_element()
        };
        telnet::escapes(all).into_iter().enumerate().map(chip).collect()
    }

    fn unframe(&mut self, ix: usize, head: bool, at: std::ops::Range<usize>, cx: &mut Context<Self>) {
        let Some(s) = self.steps.get_mut(ix) else { return };
        let all = if head { &mut s.head } else { &mut s.tail };
        if at.end <= all.len() {
            all.replace_range(at, "");
        }
        self.pull(cx);
        cx.notify();
    }

    /// A message as a field per part.
    fn parts(&self, ix: usize, by: u8, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let k = skin(cx);
        let s = &self.steps[ix];
        let n = s.send.len();
        let fields = s.send.iter().enumerate().map(|(at, (e, _))| {
            // A few widths, so the fields after this one do not move at every letter.
            let wide = match e.read(cx).value().chars().count() {
                0..=6 => 6.,
                7..=14 => 10.,
                15..=22 => 14.,
                23..=34 => 20.,
                _ => 30.,
            };
            let me = cx.entity();
            let number = div().flex_none().text_xs().text_color(k.muted).child((at + 1).to_string());
            div()
                .id(("part", at))
                .test_support()
                .w(rems(wide))
                .max_w_full()
                .font_family(CODE_FONT)
                .capture_action(cx.listener(move |this, _: &Backspace, w, cx| this.back_out(ix, at, w, cx)))
                .child(suggest::marked_field(e, entry(e).small().prefix(number), message_marks, cx))
                .context_menu(move |m, _, _| {
                    let item = |label: &'static str, i: IconName, to: usize, add: bool| {
                        let me = me.clone();
                        PopupMenuItem::new(label)
                            .icon(icon(i))
                            .on_click(move |_, w, cx| me.update(cx, |v, cx| v.part(ix, to, add, w, cx)))
                    };
                    m.item(item("Add a part before", IconName::Plus, at, true))
                        .item(item("Add a part after", IconName::Plus, at + 1, true))
                        .when(n > 1, |m| m.item(item("Remove this part", IconName::Trash, at, false)))
                })
        });
        let tip = format!("Add a part, after {}", telnet::name(by));
        let fields: Vec<_> = fields.collect();
        h_flex()
            .id("parts")
            .flex_1()
            .min_w_0()
            .flex_wrap()
            .gap_1p5()
            .children(self.frame(ix, true, cx))
            .children(fields)
            .child(
                tool("add-part", IconName::Plus, tip)
                    .on_click(cx.listener(move |this, _, w, cx| this.part(ix, n, true, w, cx))),
            )
            .children(self.frame(ix, false, cx))
    }

    /// Chooses what a message is cut by.
    fn cut_menu(&self, ix: usize, s: &Step, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (me, by) = (cx.entity(), s.by);
        let mut cuts = CUTS.to_vec();
        if let Some(b) = by.filter(|b| !cuts.contains(b)) {
            cuts.insert(0, b);
        }
        Button::new(("cut", ix))
            .ghost()
            .small()
            .label(by.map_or("One line".into(), telnet::name))
            .tip("Edit the message in parts, cut by this")
            .dropdown_caret(true)
            .dropdown_menu(move |m, _, _| {
                let item = |label: String, to: u8| {
                    let me = me.clone();
                    PopupMenuItem::new(label)
                        .checked(by.unwrap_or(0) == to)
                        .on_click(move |_, w, cx| me.update(cx, |v, cx| v.cut(ix, Some(to), w, cx)))
                };
                let m = m.max_h(px(360.)).scrollable(true).item(item("One line".into(), 0)).separator();
                cuts.iter().fold(m, |m, b| m.item(item(format!("Parts between {}", telnet::name(*b)), *b)))
            })
    }

    fn steps_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let k = skin(cx);
        let this = cx.entity();
        let n = self.steps.len();
        let rows = self.steps.iter().enumerate().map(|(ix, s)| {
            h_flex()
                .id(("step", ix))
                .gap_2()
                .when(s.by.is_some(), |d| d.items_start())
                .child(
                    div().w(rems(1.2)).flex_none().text_sm().text_color(k.muted).child((ix + 1).to_string()),
                )
                .child(match s.by {
                    Some(by) => self.parts(ix, by, cx).into_any_element(),
                    None => {
                        let e = &s.send[0].0;
                        let up = icon(IconName::ArrowUp).xsmall().text_color(k.accent);
                        let field = div()
                            .flex_1()
                            .min_w_0()
                            .font_family(CODE_FONT)
                            .child(suggest::marked_field(e, entry(e).prefix(up), message_marks, cx));
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1p5()
                            .children(self.frame(ix, true, cx))
                            .child(field)
                            .children(self.frame(ix, false, cx))
                            .into_any_element()
                    }
                })
                .child(
                    div()
                        .w(relative(if s.by.is_some() { 0.24 } else { 0.36 }))
                        .flex_none()
                        .font_family(CODE_FONT)
                        .child(suggest::field(
                            &s.expect,
                            entry(&s.expect)
                                .when(s.by.is_some(), |e| e.small())
                                .prefix(icon(IconName::ArrowDown).xsmall().text_color(k.good)),
                            cx,
                        )),
                )
                .child(self.cut_menu(ix, s, cx))
                .child(tool(("rm", ix), IconName::X, "Remove").disabled(n == 1).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.steps.remove(ix);
                        this.pull(cx);
                    },
                )))
        });
        let (e1, e2) = (this.clone(), this.clone());
        let t = &self.req.telnet;
        v_flex()
            .id("steps")
            .size_full()
            // Room for the ring around the field in use, which this would cut off.
            .p(px(4.))
            .overflow_y_scroll()
            .gap_2()
            .children(rows)
            .child(h_flex().child(
                Button::new("add").ghost().small().icon(icon(IconName::Plus)).label("Add message").on_click(
                    cx.listener(|this, _, w, cx| {
                        let s = this.step(&TelnetStep::default(), w, cx);
                        s.send[0].0.focus_handle(cx).focus(w, cx);
                        this.steps.push(s);
                        this.pull(cx);
                    }),
                ),
            ))
            .child(
                h_flex()
                    .pt_3()
                    .gap_6()
                    .flex_wrap()
                    .text_sm()
                    .child(h_flex().gap_2().child("Line ending").child(segmented(
                        "ending",
                        LineEnding::ALL.map(|l| (l, l.label().into())),
                        t.ending,
                        cx,
                        move |v, _, cx| {
                            this.update(cx, |this, cx| {
                                this.req.telnet.ending = v;
                                this.touched(cx);
                            })
                        },
                    )))
                    .child(
                        Switch::new("banner").checked(t.wait_banner).label("Read greeting first").on_click(
                            move |v, _, cx| {
                                e1.update(cx, |this, cx| {
                                    this.req.telnet.wait_banner = *v;
                                    this.touched(cx);
                                })
                            },
                        ),
                    )
                    .child(Switch::new("iac").checked(t.negotiate).label("Telnet negotiation").on_click(
                        move |v, _, cx| {
                            e2.update(cx, |this, cx| {
                                this.req.telnet.negotiate = *v;
                                this.touched(cx);
                            })
                        },
                    ))
                    .child(
                        h_flex()
                            .gap_2()
                            .child("Reply ends after")
                            .child(div().w(rems(5.)).child(entry(&self.quiet).small()))
                            .child("ms of silence"),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(k.muted)
                    .child("Use \\x02 or \\r\\n for control bytes. {{variables}} work here too. Paste a message and it falls into its parts."),
            )
            .into_any_element()
    }

    fn options_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let k = skin(cx);
        let row = |label: &'static str, el: AnyElement| {
            h_flex().gap_4().child(div().w(rems(10.)).text_sm().text_color(k.muted).child(label)).child(el)
        };
        let choice = |id: &'static str, cur: Option<bool>, set: fn(&mut RequestOptions, Option<bool>)| {
            let this = cx.entity();
            segmented(
                id,
                [(None, "Default".into()), (Some(true), "On".into()), (Some(false), "Off".into())],
                cur,
                cx,
                move |v, _, cx| {
                    this.update(cx, |this, cx| {
                        set(&mut this.req.options, v);
                        this.touched(cx);
                    })
                },
            )
            .into_any_element()
        };
        let o = &self.req.options;
        let this = cx.entity();
        let timeout = h_flex()
            .gap_2()
            .text_sm()
            .child(div().w(rems(6.)).child(entry(&self.timeout).small()))
            .child("ms")
            .into_any_element();
        let base = v_flex().id("options").size_full().overflow_y_scroll().gap_3();
        if self.req.protocol == Protocol::Telnet {
            return base.child(row("Timeout", timeout)).into_any_element();
        }
        base.child(row("Check certificates", choice("tls", o.verify_tls, |o, v| o.verify_tls = v)))
            .child(row(
                "Follow redirects",
                choice("redir", o.follow_redirects, |o, v| o.follow_redirects = v),
            ))
            .child(row(
                "HTTP version",
                segmented(
                    "http",
                    [
                        (HttpVersion::Auto, "Auto".into()),
                        (HttpVersion::Http1, "1.1".into()),
                        (HttpVersion::Http2, "2".into()),
                    ],
                    o.http_version,
                    cx,
                    move |v, _, cx| {
                        this.update(cx, |this, cx| {
                            this.req.options.http_version = v;
                            this.touched(cx);
                        })
                    },
                )
                .into_any_element(),
            ))
            .child(row("Timeout", timeout))
            .into_any_element()
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let st = state(cx);
        let s = st.read(cx);
        let path: Vec<String> = s
            .collection_of(&self.req.id)
            .and_then(|c| c.path_to(&self.req.id))
            .map(|p| p.iter().map(|f| f.name.clone()).collect())
            .unwrap_or_default();
        let saved = !path.is_empty();
        let this = cx.entity();
        h_flex()
            .w_full()
            .gap_1()
            .text_sm()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(k.muted)
                    .children(path.into_iter().flat_map(|p| {
                        [
                            div().flex_none().max_w(rems(11.)).truncate().child(p).into_any_element(),
                            icon(IconName::ChevronRight).xsmall().into_any_element(),
                        ]
                    }))
                    .child(
                        div()
                            .id("name")
                            .cursor_pointer()
                            .text_color(k.text)
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(self.req.name.clone())
                            .on_click(cx.listener(|this, _, w, cx| {
                                let me = cx.entity();
                                ask("Rename", &this.req.name.clone(), "Rename", w, cx, move |v, _, cx| {
                                    me.update(cx, |this, cx| this.rename(v, cx))
                                })
                            })),
                    ),
            )
            .when(self.req.protocol == Protocol::Http, |d| {
                d.child(tool("code", IconName::Code, "Copy as code").dropdown_menu(move |m, _, _| {
                    let item = |name: &'static str, f: fn(&http::Prepared) -> String| {
                        let this = this.clone();
                        PopupMenuItem::new(name).on_click(move |_, w, cx| {
                            let j = this.read(cx).job(cx);
                            let mut r = j.request.clone();
                            if let (Auth::Inherit, Some(a)) = (&r.auth, &j.inherited.auth) {
                                r.auth = a.clone();
                            }
                            r.auth = oauth::as_known(&r.auth, &j.scope, &j.defaults.tokens);
                            let p = http::prepare(&r, None, &j.scope);
                            copy(f(&p), "Code", w, cx);
                        })
                    };
                    m.item(item("Copy as cURL", codegen::curl))
                        .item(item("Copy as C# HttpClient", codegen::csharp))
                }))
            })
            .child(
                Button::new("save")
                    .ghost()
                    .small()
                    .icon(icon(IconName::Save))
                    .label("Save")
                    .tip("Ctrl+S")
                    .disabled(saved && !self.dirty)
                    .on_click(cx.listener(|this, _, w, cx| this.save(w, cx))),
            )
    }

    pub fn rename(&mut self, name: String, cx: &mut Context<Self>) {
        self.req.name = name.clone();
        let id = self.req.id.clone();
        // Deferred: the shell answers by refreshing every tab, this one included.
        cx.defer(move |cx| {
            let st = state(cx);
            if st.read(cx).saved(&id).is_some() {
                st.update(cx, |s, cx| s.rename(&id, name, cx));
            }
        });
        self.touched(cx);
    }
}

/// A table that scrolls inside the space it gets.
pub fn scroll(id: &'static str, v: impl IntoElement) -> Stateful<Div> {
    div().id(id).flex_1().min_h_0().w_full().overflow_y_scroll().child(v)
}

impl Render for RequestView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.sections(cx).iter().any(|s| s.0 == self.section) {
            self.section = self.sections(cx)[0].0;
        }
        let content = match self.section {
            Section::Params => scroll("params", self.params.clone()).into_any_element(),
            Section::Headers => scroll("headers", self.headers.clone()).into_any_element(),
            Section::Auth => scroll("auth", self.auth.clone()).into_any_element(),
            Section::Body => self.body_section(cx),
            Section::Scripts => self.scripts_section(cx),
            Section::Docs => {
                zooms(div().size_full().child(area(&self.docs).h(relative(1.))), cx).into_any_element()
            }
            Section::Options => self.options_section(cx),
            Section::Steps => self.steps_section(cx),
            Section::Logs => match &self.logs {
                Some(l) => l.clone().into_any_element(),
                None => div().into_any_element(),
            },
        };
        let key = format!("{:?}", self.section);
        let top = v_flex()
            .size_full()
            .px_4()
            .pt_3()
            .pb_2()
            .gap_2()
            .child(self.header(cx))
            .child(self.url_bar(cx))
            .children(self.url_hint(cx))
            .child(self.section_bar(cx))
            .child(div().flex_1().min_h_0().child(reveal(
                SharedString::from(key),
                v_flex().size_full().child(content),
                cx,
            )));
        let busy = self.mood.1 == Mood::Busy;
        // The last answer stays readable until the next one is there.
        let fade = Transition::new(Duration::from_millis(if settings(cx).animations { 180 } else { 0 }));
        let there = transition("there", if busy { 0.35 } else { 1. }, fade, window, cx);
        let bottom = div()
            .relative()
            .size_full()
            .child(
                div().size_full().opacity(there).child(match &self.many {
                    None => self.response.clone().into_any_element(),
                    Some(m) => v_flex()
                        .size_full()
                        .child(m.update(cx, |m, cx| m.summary(cx)))
                        .child(
                            h_flex()
                                .flex_1()
                                .min_h_0()
                                .items_stretch()
                                .child(div().w(rems(17.)).flex_none().h_full().child(m.clone()))
                                .child(div().flex_1().min_w_0().h_full().child(self.response.clone())),
                        )
                        .into_any_element(),
                }),
            )
            .when(busy, |d| d.children(self.waiting(cx)));
        let side = settings(cx).side_by_side;
        // Nothing sent yet, nothing to show: the request gets all the room.
        if !busy && self.many.is_none() && self.response.read(cx).is_empty() {
            return div().size_full().child(top);
        }
        let id = SharedString::from(format!("split-{}-{side}", self.req.id));
        let (group, name) =
            if side { (h_resizable(id), "answer-right") } else { (v_resizable(id), "answer-below") };
        // The pane does not cut its content to its round corners.
        let bottom = div().size_full().rounded_br(CORNER).bg(skin(cx).well).child(bottom);
        let bottom = if side { bottom } else { bottom.rounded_bl(CORNER) }.pb(CORNER);
        div().size_full().child(split(
            group,
            name,
            |a, b| {
                [
                    a.size_range(px(220.)..Pixels::MAX).child(top),
                    b.size_range(px(120.)..Pixels::MAX).child(bottom),
                ]
            },
            cx,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{Mood, RequestView};
    use crate::state::state;
    use api_er_core::{Exchange, Request};
    use gpui_kit::base::Root;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, TestAppContext, px, size};
    use std::rc::Rc;
    use std::time::Duration;

    #[gpui_kit::test]
    fn waits_and_then_shows_the_answer(cx: &mut TestAppContext) {
        crate::window_tests::open("answer", cx);
        cx.update(|cx| state(cx).update(cx, |s, cx| s.edit_settings(cx, |s| s.animations = true)));
        let mut view = None;
        let w = cx.open_window(size(px(900.), px(700.)), |window, cx| {
            let v = cx.new(|cx| RequestView::new(Request::default(), false, window, cx));
            view = Some(v.clone());
            Root::new(v, window, cx)
        });
        let view = view.unwrap();
        let mut waits = |mood: Mood, x: Option<Rc<Exchange>>| {
            view.update(cx, |v, cx| {
                v.mood = (format!("{mood:?}").into(), mood);
                if let Some(x) = x {
                    v.response.update(cx, |r, cx| r.show(x, cx));
                }
                cx.notify();
            });
            for _ in 0..30 {
                cx.run_until_parked();
                cx.update_window(w.into(), |_, window, cx| window.render_frame(cx)).unwrap();
                cx.executor().advance_clock(Duration::from_millis(20));
            }
            cx.update_window(w.into(), |_, window, _| {
                (window.try_find("waiting").is_some(), window.try_find("answer").is_some())
            })
            .unwrap()
        };
        assert_eq!(waits(Mood::Idle, None), (false, false));
        assert_eq!(waits(Mood::Busy, None), (true, false));
        let x: Exchange = serde_json::from_value(serde_json::json!({
            "id": "x", "request_id": "r", "name": "", "protocol": "http", "at": chrono::Local::now(),
            "sent": api_er_core::Sent::default(), "timing": api_er_core::Timing::default(), "error": null,
            "response": api_er_core::Response { status: 200, body: b"{}".to_vec(), ..Default::default() },
        }))
        .unwrap();
        assert_eq!(waits(Mood::Happy, Some(Rc::new(x))), (false, true));
        // Sent again: the last answer stays until the next one.
        assert_eq!(waits(Mood::Busy, None), (true, true));
    }
}

#[cfg(test)]
mod telnet_tests {
    use super::{Rc, RequestView};
    use api_er_core::{Request, TelnetStep};
    use gpui_kit::base::Root;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, Focusable as _, TestAppContext, px, size};

    #[gpui_kit::test]
    fn a_message_is_edited_in_parts(cx: &mut TestAppContext) {
        crate::window_tests::open("telnet-parts", cx);
        let mut r = Request::telnet();
        // As another tool keeps it: with the byte itself.
        let send = "CUP\u{5}7\u{5}\u{5}oat\u{3}".to_owned();
        r.telnet.steps = vec![TelnetStep { send, ..Default::default() }, TelnetStep::default()];
        let mut view = None;
        let w = cx.open_window(size(px(900.), px(700.)), |window, cx| {
            let v = cx.new(|cx| RequestView::new(r, false, window, cx));
            view = Some(v.clone());
            Root::new(v, window, cx)
        });
        let view = view.unwrap();
        let texts = |ix: usize, cx: &mut TestAppContext| {
            cx.update(|cx| {
                let v = view.read(cx);
                let all = v.steps[ix].send.iter().map(|p| p.0.read(cx).value().to_string());
                (all.collect::<Vec<_>>().join(" "), v.req.telnet.steps[ix].send.clone())
            })
        };
        assert_eq!(texts(0, cx).0, "CUP 7  oat");
        let type_in = |ix: usize, part: usize, text: &str, cx: &mut TestAppContext| {
            cx.update_window(w.into(), |_, window, cx| {
                window.activate_window();
                let e = view.read(cx).steps[ix].send[part].0.clone();
                e.focus_handle(cx).focus(window, cx);
                window.render_frame(cx);
                window.input(text, cx);
            })
            .unwrap();
            cx.run_until_parked();
        };
        type_in(0, 2, "milk", cx);
        assert_eq!(texts(0, cx).1, r"CUP\x057\x05milk\x05oat\x03");
        // The separator itself makes a part.
        type_in(0, 2, r"\x05cold", cx);
        assert_eq!(texts(0, cx).0, "CUP 7 milk cold oat");
        // A byte typed as an escape gets its name, and one Backspace takes it away whole.
        type_in(0, 1, r"\x03", cx);
        assert_eq!(texts(0, cx).0, "CUP 7‹ETX› milk cold oat");
        let backspace = |cx: &mut TestAppContext| {
            cx.update_window(w.into(), |_, window, cx| {
                window.render_frame(cx);
                window.press("backspace", cx);
            })
            .unwrap();
            cx.run_until_parked();
        };
        backspace(cx);
        assert_eq!(texts(0, cx).0, "CUP 7 milk cold oat");
        // Emptied, one more takes the part away and goes on in the one before.
        backspace(cx);
        assert_eq!(texts(0, cx).0, "CUP  milk cold oat");
        backspace(cx);
        assert_eq!(texts(0, cx).0, "CUP milk cold oat");
        backspace(cx);
        assert_eq!(texts(0, cx), ("CU milk cold oat".into(), r"CU\x05milk\x05cold\x05oat\x03".into()));
        // Typed at the end, ETX leaves the field. Its cross takes it away.
        let tail = |cx: &mut TestAppContext| cx.update(|cx| view.read(cx).steps[1].tail.clone());
        type_in(1, 0, r"\x02HI\x03", cx);
        assert_eq!((texts(1, cx).0.as_str(), tail(cx).as_str()), ("HI", r"\x03"));
        assert_eq!(texts(1, cx).1, r"\x02HI\x03");
        for _ in 0..2 {
            cx.update_window(w.into(), |_, window, cx| {
                window.render_frame(cx);
                let id = if view.read(cx).steps[1].head.is_empty() { 101usize } else { 100 };
                window.click(("frame-drop", id), cx);
            })
            .unwrap();
            cx.run_until_parked();
        }
        assert_eq!(texts(1, cx).1, "HI");
        cx.update_window(w.into(), |_, window, cx| {
            view.update(cx, |v, cx| v.cut(1, None, window, cx));
            let e = view.read(cx).steps[1].send[0].0.clone();
            e.update(cx, |e, cx| e.set_value("", window, cx));
            view.update(cx, |v, cx| v.pull(cx));
        })
        .unwrap();
        // A whole message pasted in an empty one falls apart.
        type_in(1, 0, "TEA\u{5}9", cx);
        assert_eq!(texts(1, cx), ("TEA 9".into(), r"TEA\x059".into()));
        // One line and back, by hand.
        cx.update_window(w.into(), |_, window, cx| {
            view.update(cx, |v, cx| {
                v.cut(1, Some(0), window, cx);
                assert_eq!((v.steps[1].send.len(), v.req.telnet.steps[1].parts), (1, Some(0)));
                v.cut(1, Some(5), window, cx);
                v.part(1, 1, true, window, cx);
                assert_eq!(v.req.telnet.steps[1].send, r"TEA\x05\x059");
                v.part(1, 1, false, window, cx);
                assert_eq!(v.req.telnet.steps[1].send, r"TEA\x059");
            });
            window.render_frame(cx);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn an_answer_names_its_control_bytes(cx: &mut TestAppContext) {
        use crate::response_view::ResponseView;
        crate::window_tests::open("telnet-names", cx);
        let x: api_er_core::Exchange = serde_json::from_value(serde_json::json!({
            "id": "x", "request_id": "r", "name": "Cup", "protocol": "telnet", "at": chrono::Local::now(),
            "sent": { "method": "TCP", "url": "till:23", "headers": [], "body": "" },
            "timing": api_er_core::Timing::default(), "error": null,
            "response": api_er_core::Response { body: b"CUP\x05\x0512.50\x03".into(), ..Default::default() },
        }))
        .unwrap();
        let mut view = None;
        let w = cx.open_window(size(px(900.), px(600.)), |window, cx| {
            let v = cx.new(|cx| ResponseView::new(window, cx));
            v.update(cx, |v, cx| v.show(Rc::new(x), cx));
            view = Some(v.clone());
            Root::new(v, window, cx)
        });
        cx.update_window(w.into(), |_, window, cx| {
            window.render_frame(cx);
            let (text, marked) = view.unwrap().read(cx).shown(cx);
            assert_eq!(text, "CUPENQENQ12.50ETX");
            // Three names and a number.
            assert_eq!(marked, 4);
        })
        .unwrap();
    }
}
