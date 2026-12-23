//! Auth picker shared by requests, folders and collections.

use crate::kv::Changed;
use crate::suggest;
use crate::ui::*;
use api_er_core::Auth;

pub struct AuthEditor {
    kind: usize,
    /// Two fields are enough for every kind.
    a: Entity<InputState>,
    b: Entity<InputState>,
    in_query: bool,
    /// Requests and folders can inherit, a collection cannot.
    can_inherit: bool,
    _subs: [Subscription; 2],
}

impl EventEmitter<Changed> for AuthEditor {}

const KINDS: [&str; 5] = ["Inherit", "None", "Basic", "Bearer", "API key"];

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
        let mut s = Self { kind, a, b, in_query, can_inherit, _subs };
        s.mask(window, cx);
        s
    }

    /// Passwords and tokens are dots, unless they are just a `{{variable}}`.
    fn mask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let secret = |e: &Entity<InputState>, on: bool, cx: &App| {
            on && !e.read(cx).value().trim_start().starts_with("{{")
        };
        let (ma, mb) = (secret(&self.a, self.kind == 3, cx), secret(&self.b, self.kind >= 2, cx));
        self.a.update(cx, |i, cx| i.set_masked(ma, window, cx));
        self.b.update(cx, |i, cx| i.set_masked(mb, window, cx));
    }

    pub fn value(&self, cx: &App) -> Auth {
        let (a, b) = (self.a.read(cx).value().to_string(), self.b.read(cx).value().to_string());
        match self.kind {
            0 => Auth::Inherit,
            1 => Auth::None,
            2 => Auth::Basic { username: a, password: b },
            3 => Auth::Bearer { token: a },
            _ => Auth::ApiKey { key: a, value: b, in_query: self.in_query },
        }
    }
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
        let field = |label: &'static str, e: &Entity<InputState>| {
            h_flex()
                .gap_3()
                .max_w(rems(36.))
                .child(div().w(rems(6.)).flex_none().text_sm().text_color(k.muted).child(label))
                .child(suggest::field(e, Input::new(e).mask_toggle(), cx))
        };
        v_flex()
            .gap_4()
            .child(h_flex().child(segmented("auth", kinds, self.kind, cx, move |v, w, cx| {
                this.update(cx, |this, cx| {
                    this.kind = v;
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
                _ => {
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
            })
    }
}
