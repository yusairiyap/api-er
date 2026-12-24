//! Auth picker shared by requests, folders and collections.

use crate::kv::Changed;
use crate::state::state;
use crate::suggest;
use crate::ui::*;
use api_er_core::oauth::{self, Token};
use api_er_core::{Auth, Grant, Id, OAuth2};
use gpui_kit::component::switch::Switch;

pub struct AuthEditor {
    kind: usize,
    /// Two fields are enough for every kind but the last.
    a: Entity<InputState>,
    b: Entity<InputState>,
    in_query: bool,
    /// Requests and folders can inherit, a collection cannot.
    can_inherit: bool,
    owner: Id,
    /// Made once someone picks it: ten fields for each open request add up.
    oauth: Option<OAuthForm>,
    _subs: [Subscription; 2],
}

struct OAuthForm {
    grant: Grant,
    in_body: bool,
    /// In the order of [`FIELDS`].
    fields: Vec<Entity<InputState>>,
    /// The less usual fields are open.
    more: bool,
    busy: Option<tokio::task::AbortHandle>,
    error: Option<String>,
    _tick: Task<()>,
    _subs: Vec<Subscription>,
}

impl Drop for OAuthForm {
    fn drop(&mut self) {
        self.busy.iter().for_each(|b| b.abort());
    }
}

/// Label and example.
const FIELDS: [(&str, &str); 9] = [
    ("Sign-in URL", "https://login.example.com/authorize"),
    ("Token URL", "https://login.example.com/token"),
    ("Client ID", ""),
    ("Client secret", "Empty for a public client"),
    ("Username", ""),
    ("Password", ""),
    ("Scope", "openid profile"),
    ("Audience", "Only if the server asks for one"),
    ("Redirect URL", "http://127.0.0.1 on any free port"),
];
const SIGN_IN: usize = 0;
const SECRET: usize = 3;
const USER: usize = 4;
const PASSWORD: usize = 5;
const AUDIENCE: usize = 7;
const REDIRECT: usize = 8;

impl EventEmitter<Changed> for AuthEditor {}

const OAUTH: usize = 5;
const KINDS: [&str; 6] = ["Inherit", "None", "Basic", "Bearer", "API key", "OAuth 2"];

impl AuthEditor {
    pub fn new(
        auth: &Auth,
        can_inherit: bool,
        owner: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (mut kind, a, b, in_query) = match auth {
            Auth::Inherit => (0, "", "", false),
            Auth::None => (1, "", "", false),
            Auth::Basic { username, password } => (2, username.as_str(), password.as_str(), false),
            Auth::Bearer { token } => (3, token.as_str(), "", false),
            Auth::ApiKey { key, value, in_query } => (4, key.as_str(), value.as_str(), *in_query),
            Auth::OAuth2(_) => (OAUTH, "", "", false),
        };
        if !can_inherit && kind == 0 {
            kind = 1;
        }
        let a = suggest::line(a, "", owner, window, cx);
        let b = suggest::line(b, "", owner, window, cx);
        let on = |_: &mut Self, _, e: &InputEvent, cx: &mut Context<Self>| {
            if matches!(e, InputEvent::Change) {
                cx.emit(Changed);
            }
        };
        let _subs = [cx.subscribe(&a, on), cx.subscribe(&b, on)];
        let mut s = Self { kind, a, b, in_query, can_inherit, owner: owner.into(), oauth: None, _subs };
        if let Auth::OAuth2(o) = auth {
            s.oauth = Some(s.form(o, window, cx));
        }
        s.mask(window, cx);
        s
    }

    fn form(&self, o: &OAuth2, window: &mut Window, cx: &mut Context<Self>) -> OAuthForm {
        let values = [
            &o.auth_url,
            &o.token_url,
            &o.client_id,
            &o.client_secret,
            &o.username,
            &o.password,
            &o.scope,
            &o.audience,
            &o.redirect,
        ];
        let fields: Vec<_> = values
            .into_iter()
            .zip(FIELDS)
            .map(|(v, (_, hint))| suggest::line(v, hint, &self.owner, window, cx))
            .collect();
        let mut _subs: Vec<_> = fields
            .iter()
            .map(|f| {
                cx.subscribe(f, |_, _, e: &InputEvent, cx| {
                    if matches!(e, InputEvent::Change) {
                        cx.emit(Changed);
                        cx.notify();
                    }
                })
            })
            .collect();
        // Another environment is another token, and sending may bring a new one.
        _subs.push(cx.observe(&state(cx), |_, _, cx| cx.notify()));
        // The time left goes down by itself.
        let _tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(20)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        let more = !o.audience.is_empty() || !o.redirect.is_empty() || o.in_body;
        OAuthForm { grant: o.grant, in_body: o.in_body, fields, more, busy: None, error: None, _tick, _subs }
    }

    /// Passwords and tokens are dots, unless they are just a `{{variable}}`.
    fn mask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let secret = |e: &Entity<InputState>, on: bool, cx: &App| {
            on && !e.read(cx).value().trim_start().starts_with("{{")
        };
        let (ma, mb) = (secret(&self.a, self.kind == 3, cx), secret(&self.b, self.kind >= 2, cx));
        self.a.update(cx, |i, cx| i.set_masked(ma, window, cx));
        self.b.update(cx, |i, cx| i.set_masked(mb, window, cx));
        for i in self.oauth.iter().flat_map(|o| [&o.fields[SECRET], &o.fields[PASSWORD]]) {
            let on = secret(i, true, cx);
            i.update(cx, |i, cx| i.set_masked(on, window, cx));
        }
    }

    pub fn value(&self, cx: &App) -> Auth {
        let (a, b) = (self.a.read(cx).value().to_string(), self.b.read(cx).value().to_string());
        match self.kind {
            0 => Auth::Inherit,
            1 => Auth::None,
            2 => Auth::Basic { username: a, password: b },
            3 => Auth::Bearer { token: a },
            4 => Auth::ApiKey { key: a, value: b, in_query: self.in_query },
            _ => Auth::OAuth2(Box::new(self.oauth(cx))),
        }
    }

    fn oauth(&self, cx: &App) -> OAuth2 {
        let Some(f) = &self.oauth else { return OAuth2::default() };
        let mut all = f.fields.iter().map(|f| f.read(cx).value().to_string());
        let mut next = || all.next().unwrap_or_default();
        OAuth2 {
            grant: f.grant,
            auth_url: next(),
            token_url: next(),
            client_id: next(),
            client_secret: next(),
            username: next(),
            password: next(),
            scope: next(),
            audience: next(),
            redirect: next(),
            in_body: f.in_body,
        }
    }

    fn token(&self, cx: &App) -> Option<Token> {
        let s = state(cx).read(cx);
        s.tokens.of(&self.oauth(cx), &s.scope(&self.owner))
    }

    /// Sign in, or use what is left of the last time.
    fn get_token(&mut self, renew: bool, cx: &mut Context<Self>) {
        let o = self.oauth(cx);
        let s = state(cx).read(cx);
        let (scope, d) = (s.scope(&self.owner), s.http());
        let Some(f) = &mut self.oauth else { return };
        let (tx, rx) = tokio::sync::oneshot::channel::<String>();
        let task = RT.spawn(async move {
            if renew {
                oauth::renew(&o, &scope, &d).await
            } else {
                oauth::sign_in(&o, &scope, &d, |url| drop(tx.send(url))).await
            }
        });
        f.busy = Some(task.abort_handle());
        f.error = None;
        cx.notify();
        cx.spawn(async move |_, cx| {
            if let Ok(url) = rx.await {
                cx.update(|cx| cx.open_url(&url));
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            // Given up: that is drawn already.
            let r = match task.await {
                Err(e) if e.is_cancelled() => return,
                Err(e) => Err(e.into()),
                Ok(r) => r,
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(f) = &mut this.oauth {
                    f.busy = None;
                    f.error = r.err().map(|e| format!("{e:#}"));
                }
                state(cx).update(cx, |s, cx| s.net_changed(cx));
                cx.notify();
            });
        })
        .detach();
    }

    fn give_up(&mut self, cx: &mut Context<Self>) {
        if let Some(b) = self.oauth.as_mut().and_then(|f| f.busy.take()) {
            b.abort();
        }
        cx.notify();
    }

    fn forget(&mut self, cx: &mut Context<Self>) {
        let o = self.oauth(cx);
        state(cx).update(cx, |s, cx| {
            let scope = s.scope(&self.owner);
            s.tokens.forget(&o, &scope);
            s.net_changed(cx);
        });
        cx.notify();
    }

    /// The token there is, and what to do about it.
    fn token_row(&self, f: &OAuthForm, cx: &mut Context<Self>) -> AnyElement {
        let k = skin(cx);
        let browser = f.grant == Grant::Browser;
        let token = self.token(cx);
        let (color, text) = match &token {
            _ if f.busy.is_some() && browser => (k.accent, "Waiting for you in the browser".to_owned()),
            _ if f.busy.is_some() => (k.accent, "Asking for a token".into()),
            None if browser => (k.muted, "Not signed in".into()),
            None => (k.muted, "No token yet. Sending gets one".into()),
            Some(t) => left(t, k.good, k.warn),
        };
        let busy = f.busy.is_some();
        let main = match (browser, token.is_some()) {
            (true, false) => "Sign in",
            (true, true) => "Sign in again",
            (false, _) => "Get new token",
        };
        let copied = token.clone();
        let renewable = token.as_ref().is_some_and(|t| !t.refresh.is_empty());
        h_flex()
            .id("token")
            .gap_2()
            .flex_wrap()
            .child(
                h_flex()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .rounded_full()
                    .bg(color.opacity(0.12))
                    .text_sm()
                    .child(div().size(rems(0.5)).rounded_full().bg(color))
                    .child(text),
            )
            .map(|d| {
                if busy {
                    let stop = Button::new("stop").small().label("Cancel");
                    return d.child(stop.on_click(cx.listener(|this, _, _, cx| this.give_up(cx))));
                }
                let get = Button::new("get-token").small().label(main);
                let get = if token.is_none() { get.primary() } else { get };
                d.child(get.on_click(cx.listener(|this, _, _, cx| this.get_token(false, cx))))
                    .when(renewable, |d| {
                        d.child(
                            Button::new("renew")
                                .small()
                                .label("Renew")
                                .on_click(cx.listener(|this, _, _, cx| this.get_token(true, cx))),
                        )
                    })
                    .when_some(copied, |d, t| {
                        d.child(
                            tool("copy-token", IconName::Copy, "Copy token")
                                .on_click(move |_, w, cx| copy(t.access.clone(), "Token", w, cx)),
                        )
                        .child(
                            tool("forget", IconName::Trash, "Forget token")
                                .on_click(cx.listener(|this, _, _, cx| this.forget(cx))),
                        )
                    })
            })
            .test_support()
            .into_any_element()
    }

    fn oauth_page(&self, cx: &mut Context<Self>) -> Div {
        let Some(f) = &self.oauth else { return div() };
        let k = skin(cx);
        let this = cx.entity();
        let label =
            |name: &'static str| div().w(rems(7.)).flex_none().text_sm().text_color(k.muted).child(name);
        let shown = |i: usize| match i {
            SIGN_IN => f.grant == Grant::Browser,
            USER | PASSWORD => f.grant == Grant::Password,
            AUDIENCE => f.more,
            REDIRECT => f.more && f.grant == Grant::Browser,
            _ => true,
        };
        let grants = [
            (Grant::Browser, "Browser sign-in".into()),
            (Grant::Client, "Client credentials".into()),
            (Grant::Password, "Password".into()),
        ];
        v_flex()
            .gap_4()
            .child(h_flex().gap_3().child(label("Grant")).child(segmented(
                "grant",
                grants,
                f.grant,
                cx,
                move |v, _, cx| {
                    this.update(cx, |this, cx| {
                        this.give_up(cx);
                        this.oauth.iter_mut().for_each(|f| (f.grant, f.error) = (v, None));
                        cx.emit(Changed);
                        cx.notify();
                    })
                },
            )))
            .children(f.fields.iter().enumerate().filter(|(i, _)| shown(*i)).map(|(i, e)| {
                let el = entry(e);
                let el = if i == SECRET || i == PASSWORD { el.mask_toggle() } else { el };
                h_flex().gap_3().max_w(rems(44.)).child(label(FIELDS[i].0)).child(suggest::field(e, el, cx))
            }))
            .when(f.more, |d| {
                d.child(
                    h_flex().gap_3().child(label("")).child(
                        Switch::new("in-body")
                            .checked(f.in_body)
                            .label("Send client ID and secret in the body")
                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                this.oauth.iter_mut().for_each(|f| f.in_body = *v);
                                cx.emit(Changed);
                                cx.notify();
                            })),
                    ),
                )
            })
            .when(!f.more, |d| {
                d.child(h_flex().gap_3().child(label("")).child(
                    Button::new("more").ghost().small().label("More options").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.oauth.iter_mut().for_each(|f| f.more = true);
                            cx.notify();
                        },
                    )),
                ))
            })
            .child(h_flex().gap_3().child(label("Token")).child(self.token_row(f, cx)))
            .when_some(f.error.clone(), |d, e| {
                d.child(div().max_w(rems(44.)).text_sm().text_color(k.bad).child(e))
            })
    }
}

/// How long a token is still good for.
fn left(t: &Token, good: Hsla, warn: Hsla) -> (Hsla, String) {
    let again = if t.refresh.is_empty() { "Over" } else { "Over, renewed when you send" };
    if t.is_over() {
        return (warn, again.into());
    }
    let Some(end) = t.expires else { return (good, "Signed in".into()) };
    let min = (end - chrono::Local::now()).num_minutes();
    let time = match min {
        m if m >= 2880 => format!("{} days", m / 1440),
        m if m >= 120 => format!("{} h", m / 60),
        m if m >= 1 => format!("{m} min"),
        _ => "less than a minute".into(),
    };
    (if min < 5 { warn } else { good }, format!("Good for {time}"))
}

impl Render for AuthEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let this = cx.entity();
        let kinds = KINDS
            .iter()
            .enumerate()
            .filter(|(i, _)| self.can_inherit || *i > 0)
            .map(|(i, n)| (i, SharedString::from(*n)));
        let sign_in = (self.kind == OAUTH).then(|| self.oauth_page(cx));
        let field = |label: &'static str, e: &Entity<InputState>| {
            h_flex()
                .gap_3()
                .max_w(rems(36.))
                .child(div().w(rems(6.)).flex_none().text_sm().text_color(k.muted).child(label))
                .child(suggest::field(e, entry(e).mask_toggle(), cx))
        };
        v_flex()
            .gap_4()
            .child(h_flex().child(segmented("auth", kinds, self.kind, cx, move |v, w, cx| {
                this.update(cx, |this, cx| {
                    this.kind = v;
                    if v == OAUTH && this.oauth.is_none() {
                        this.oauth = Some(this.form(&OAuth2::default(), w, cx));
                    }
                    this.mask(w, cx);
                    cx.emit(Changed);
                    cx.notify();
                })
            })))
            .map(|d| match self.kind {
                0 => d.child(div().text_sm().text_color(k.muted).child("Uses the auth of the folder above.")),
                1 => d.child(div().text_sm().text_color(k.muted).child("Nothing is sent.")),
                2 => d.child(field("Username", &self.a)).child(field("Password", &self.b)),
                3 => d.child(field("Token", &self.a)),
                4 => {
                    let this = cx.entity();
                    let places = [(false, "Header".into()), (true, "Query".into())];
                    d.child(field("Name", &self.a)).child(field("Value", &self.b)).child(
                        h_flex()
                            .gap_3()
                            .child(div().w(rems(6.)).text_sm().text_color(k.muted).child("Send in"))
                            .child(segmented("place", places, self.in_query, cx, move |v, _, cx| {
                                this.update(cx, |this, cx| {
                                    this.in_query = v;
                                    cx.emit(Changed);
                                    cx.notify();
                                })
                            })),
                    )
                }
                _ => d.children(sign_in),
            })
    }
}
