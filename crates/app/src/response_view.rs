//! What came back: body, headers, tests, timing and the full log. In a tab, or in a popup.

use crate::log_text::{COLOURED, LogText, telnet, with_names};
use crate::mood::{Mood, mood};
use crate::state::{Go, settings, state};
use crate::theme::Skin;
use crate::ui::*;
use crate::zoom::zooms;
use api_er_core::telnet::{hex_dump, named, printable};
use api_er_core::{Exchange, Protocol, transcript};
use gpui_kit::component::input::{TextDecoration, TextDecorationCollection};
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tab {
    /// What was sent. Only where the request is not beside it.
    Sent,
    Body,
    Headers,
    Tests,
    Timing,
    Log,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum As {
    Pretty,
    Raw,
    Hex,
}

pub struct SaveExample(pub Rc<Exchange>);

pub struct ResponseView {
    x: Option<Rc<Exchange>>,
    /// On its own, away from the request.
    alone: bool,
    sent: Entity<EditorState>,
    example: bool,
    tab: Tab,
    show_as: As,
    body: Entity<EditorState>,
    /// Where the body shows the name of a control byte, in an answer over telnet.
    names: Option<Vec<Range<usize>>>,
    marks: TextDecorationCollection,
    log: LogText,
    /// Fill the editors on the next draw, where a window is at hand.
    stale: bool,
}

impl EventEmitter<SaveExample> for ResponseView {}

/// Above this, formatting and colouring cost more than they help.
const BIG: usize = 3 << 20;

impl ResponseView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let body = editor("", "json", window, cx);
        let marks = body.update(cx, |e, cx| e.create_decorations_collection(vec![], cx));
        // A new look has new colours.
        cx.observe_global::<Skin>(|this, cx| this.paint(cx)).detach();
        Self {
            names: None,
            marks,
            x: None,
            alone: false,
            sent: editor("", "json", window, cx),
            example: false,
            tab: Tab::Body,
            show_as: As::Pretty,
            body,
            log: LogText::new("", window, cx),
            stale: false,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.x.is_none()
    }

    /// What is shown, unless it is an example.
    pub fn answer(&self) -> Option<&Rc<Exchange>> {
        self.x.as_ref().filter(|_| !self.example)
    }

    pub fn show(&mut self, x: Rc<Exchange>, cx: &mut Context<Self>) {
        self.example = false;
        self.x = Some(x);
        self.stale = true;
        cx.notify();
    }

    pub fn show_example(&mut self, x: Rc<Exchange>, cx: &mut Context<Self>) {
        self.show(x, cx);
        self.example = true;
        self.tab = Tab::Body;
    }

    /// An answer over telnet that is small enough to colour.
    fn names(&self, x: &Exchange) -> Option<(String, Vec<Range<usize>>)> {
        let r = x.response.as_ref()?;
        let fits = x.protocol == Protocol::Telnet && self.show_as == As::Pretty && r.body.len() <= COLOURED;
        fits.then(|| named(&r.body))
    }

    fn paint(&self, cx: &mut App) {
        let new = self.names.as_ref().map(|n| with_names(&self.body.read(cx).value(), n, cx));
        let new = new.into_iter().flatten().map(|(r, s)| TextDecoration::new(r, s)).collect();
        self.marks.set(new, cx);
    }

    #[cfg(test)]
    pub fn shown(&self, cx: &App) -> (String, usize) {
        (self.body.read(cx).value().to_string(), self.marks.get_ranges(cx).len())
    }

    fn copy_body(&self, window: &mut Window, cx: &mut App) {
        let r = self.x.as_ref().and_then(|x| x.response.as_ref());
        // Names are for reading. Escapes can go into a message again.
        let text = match r.filter(|_| self.names.is_some()) {
            Some(r) => printable(&r.body),
            None => self.body.read(cx).value().to_string(),
        };
        copy(text, "Body", window, cx);
    }

    fn body_text(&self, x: &Exchange) -> (String, &'static str) {
        let Some(r) = &x.response else { return (String::new(), "text") };
        let ct = r.header("content-type").unwrap_or("").to_lowercase();
        match self.show_as {
            As::Hex => (hex_dump(&r.body[..r.body.len().min(1 << 20)]), "text"),
            _ if x.protocol == Protocol::Telnet => (printable(&r.body), "text"),
            As::Raw => (r.text(), "text"),
            As::Pretty if r.body.len() > BIG => (r.text(), "text"),
            As::Pretty => {
                let t = r.text();
                let start = t.trim_start();
                if ct.contains("json") || start.starts_with(['{', '[']) {
                    (transcript::pretty(&t), "json")
                } else if ct.contains("xml") || ct.contains("html") || start.starts_with('<') {
                    (indent_markup(&t), "html")
                } else if ct.contains("javascript") {
                    (t, "javascript")
                } else {
                    (t, "text")
                }
            }
        }
    }

    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stale = false;
        let Some(x) = self.x.clone() else { return };
        let (text, lang) = match self.names(&x) {
            Some((text, names)) => {
                self.names = Some(names);
                (text, "text")
            }
            None => {
                self.names = None;
                self.body_text(&x)
            }
        };
        self.body.update(cx, |e, cx| {
            e.set_highlighter(lang, cx);
            e.set_value(text, window, cx);
        });
        self.paint(cx);
        if self.alone {
            let body = &x.sent.body;
            let json = body.trim_start().starts_with(['{', '[']);
            let text = if json { transcript::pretty(body) } else { body.clone() };
            self.sent.update(cx, |e, cx| {
                e.set_highlighter(if json { "json" } else { "text" }, cx);
                e.set_value(text, window, cx);
            });
        }
        let redact = settings(cx).redact_logs;
        self.log.set(transcript::full(&x, redact), window, cx);
    }

    fn save_body(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.x.as_ref().and_then(|x| x.response.clone()) else { return };
        let ext = match r.header("content-type").unwrap_or("") {
            c if c.contains("json") => "json",
            c if c.contains("xml") => "xml",
            c if c.contains("html") => "html",
            c if c.contains("pdf") => "pdf",
            c if c.contains("png") => "png",
            c if c.contains("jpeg") => "jpg",
            _ => "txt",
        };
        save_file(&format!("response.{ext}"), r.body, window, cx);
    }

    fn strip(&self, x: &Exchange, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let m = Mood::of(x);
        let color = match &x.response {
            Some(r) if x.protocol == Protocol::Http => k.status(r.status),
            Some(_) if x.ok() => k.good,
            _ => k.bad,
        };
        let label = match &x.response {
            Some(r) if x.protocol == Protocol::Http => format!("{} {}", r.status, r.status_text),
            Some(_) if x.ok() => "Answered".into(),
            Some(_) => "Unexpected reply".into(),
            None => "Failed".into(),
        };
        let fact = |i: IconName, t: String| {
            h_flex().gap_1().text_sm().text_color(k.muted).child(icon(i).xsmall()).child(t)
        };
        let failed = x.tests.iter().filter(|t| !t.passed).count();
        let mut tabs = vec![];
        if self.alone && x.protocol == Protocol::Http {
            tabs.push((Tab::Sent, "Request", None));
        }
        tabs.push((Tab::Body, if self.alone { "Response" } else { "Body" }, None));
        if x.protocol == Protocol::Http {
            tabs.push((Tab::Headers, "Headers", None));
        }
        if !x.tests.is_empty() || !x.console.is_empty() {
            let n = format!("{}/{}", x.tests.len() - failed, x.tests.len());
            tabs.push((Tab::Tests, "Tests", Some((n, failed > 0))));
        }
        if !self.example {
            tabs.push((Tab::Timing, "Timing", None));
        }
        tabs.push((Tab::Log, "Full log", None));
        h_flex()
            .w_full()
            .gap_4()
            .px_4()
            .py_2()
            .flex_wrap()
            .child(h_flex().gap_2().child(mood(x.id.clone(), m, 1.8, cx)).child(slide(
                SharedString::from(format!("status-{}", x.id)),
                -14.,
                0.,
                div().font_weight(FontWeight::BOLD).text_color(color).child(label),
                cx,
            )))
            .when(self.example, |d| d.child(fact(IconName::BookOpen, "Example".into())))
            .when(!self.example, |d| d.child(fact(IconName::Timer, ms(x.timing.total_ms))))
            .child(fact(IconName::ArrowDownToLine, bytes(x.bytes())))
            .child(div().flex_1())
            .child(h_flex().gap_3().children(tabs.into_iter().map(|(t, label, n)| {
                let on = t == self.tab;
                let el = h_flex()
                    .id(label)
                    .gap_1()
                    .text_sm()
                    .cursor_pointer()
                    .map(|d| {
                        if on {
                            d.text_color(k.accent).font_weight(FontWeight::SEMIBOLD)
                        } else {
                            d.text_color(k.muted).hover(|d| d.text_color(k.text))
                        }
                    })
                    .child(label)
                    .when_some(n, |d, (n, bad)| {
                        d.child(div().text_xs().text_color(if bad { k.bad } else { k.good }).child(n))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tab = t;
                        cx.notify();
                    }));
                if !on {
                    return el.into_any_element();
                }
                let key = SharedString::from(format!("on-{label}"));
                animate(key, 200, el, cx, |d, t| d.opacity(0.4 + 0.6 * t))
            })))
    }

    fn body_tab(&self, x: &Rc<Exchange>, cx: &mut Context<Self>) -> AnyElement {
        let k = skin(cx);
        if let Some(e) = &x.error {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_4()
                .px_8()
                .child(mood(x.id.clone(), Mood::Sad, 5., cx))
                .child(div().text_center().max_w(rems(40.)).child(e.clone()))
                .into_any_element();
        }
        let this = cx.entity();
        let x2 = x.clone();
        v_flex()
            .size_full()
            .relative()
            .child(zooms(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(area(&self.body).readonly(true).bordered(false).h(relative(1.))),
                cx,
            ))
            .child(
                h_flex()
                    .absolute()
                    .top_1()
                    .right_4()
                    .gap_1()
                    .p_0p5()
                    .rounded(px(10.))
                    .bg(k.well)
                    .child(segmented(
                        "as",
                        [As::Pretty, As::Raw, As::Hex].map(|a| (a, format!("{a:?}").into())),
                        self.show_as,
                        cx,
                        move |v, _, cx| {
                            this.update(cx, |this, cx| {
                                this.show_as = v;
                                this.stale = true;
                                cx.notify();
                            })
                        },
                    ))
                    .child(
                        tool("copy", IconName::Copy, "Copy body")
                            .on_click(cx.listener(|this, _, w, cx| this.copy_body(w, cx))),
                    )
                    .child(
                        tool("save", IconName::ArrowDownToLine, "Save to a file")
                            .on_click(cx.listener(|this, _, w, cx| this.save_body(w, cx))),
                    )
                    .when(
                        !self.alone
                            && !self.example
                            && x.protocol == Protocol::Http
                            && settings(cx).tools.examples,
                        |d| {
                            d.child(
                                tool("example", IconName::BookOpen, "Save as example").on_click(
                                    cx.listener(move |_, _, _, cx| cx.emit(SaveExample(x2.clone()))),
                                ),
                            )
                        },
                    ),
            )
            .into_any_element()
    }

    fn sent_tab(&self, x: &Exchange, cx: &App) -> AnyElement {
        let k = skin(cx);
        let url = x.sent.url.clone();
        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex()
                    .mx_4()
                    .px_3()
                    .py_2()
                    .gap_3()
                    .items_start()
                    .rounded(px(9.))
                    .bg(k.raised)
                    .text_sm()
                    .child(badge(&x.sent.method, cx))
                    .child(div().flex_1().min_w_0().font_family(CODE_FONT).child(url.clone()))
                    .child(
                        tool("copy-url", IconName::Copy, "Copy URL")
                            .xsmall()
                            .on_click(move |_, w, cx| copy(url.clone(), "URL", w, cx)),
                    ),
            )
            .child(if x.sent.body.is_empty() {
                div().px_4().text_sm().text_color(k.muted).child("Sent without a body").into_any_element()
            } else {
                zooms(
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(area(&self.sent).readonly(true).bordered(false).h(relative(1.))),
                    cx,
                )
                .into_any_element()
            })
            .into_any_element()
    }

    fn headers_tab(&self, x: &Exchange, cx: &App) -> AnyElement {
        let k = skin(cx);
        let table = |title: &'static str, id: &'static str, rows: &[(String, String)]| {
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(title))
                .children(rows.iter().enumerate().map(|(i, (n, v))| {
                    let text = format!("{n}: {v}");
                    h_flex()
                        .id((id, i))
                        .items_start()
                        .gap_3()
                        .py_1()
                        .px_1()
                        .rounded(px(5.))
                        .text_sm()
                        .border_b_1()
                        .border_color(k.border.opacity(0.4))
                        .cursor_pointer()
                        .hover(|d| d.bg(k.raised))
                        .child(div().w(relative(0.36)).flex_none().text_color(k.muted).child(n.clone()))
                        .child(div().flex_1().min_w_0().font_family(CODE_FONT).child(v.clone()))
                        .on_click(move |_, w, cx| copy(text.clone(), "Header", w, cx))
                }))
        };
        h_flex()
            .id("headers")
            .size_full()
            .overflow_y_scroll()
            .items_start()
            .gap_6()
            .px_4()
            .pb_4()
            .child(table("Received", "rh", x.response.as_ref().map_or(&[][..], |r| &r.headers)))
            .child(table("Sent", "sh", &x.sent.headers))
            .into_any_element()
    }

    fn tests_tab(&self, x: &Exchange, cx: &App) -> AnyElement {
        let k = skin(cx);
        v_flex()
            .id("tests")
            .size_full()
            .overflow_y_scroll()
            .px_4()
            .pb_4()
            .gap_1()
            .children(x.tests.iter().enumerate().map(|(ix, t)| {
                let (i, c) = if t.passed { (IconName::Check, k.good) } else { (IconName::X, k.bad) };
                let line = h_flex()
                    .relative()
                    .items_start()
                    .gap_2()
                    .p_2()
                    .rounded(px(7.))
                    .bg(c.opacity(0.1))
                    .text_sm()
                    .child(icon(i).small().text_color(c))
                    .child(v_flex().child(t.name.clone()).when(!t.message.is_empty(), |d| {
                        d.child(
                            div()
                                .text_xs()
                                .font_family(CODE_FONT)
                                .text_color(k.muted)
                                .child(t.message.clone()),
                        )
                    }));
                let key = SharedString::from(format!("test-{}-{ix}", x.id));
                animate(key, 290, line, cx, move |d, t| {
                    let t = stagger(t, ix);
                    d.opacity(t).left(px(-12. * (1. - t)))
                })
            }))
            .children(x.console.iter().map(|l| {
                let c = match l.level.as_str() {
                    "error" => k.bad,
                    "warn" => k.warn,
                    _ => k.muted,
                };
                h_flex()
                    .items_start()
                    .gap_2()
                    .px_2()
                    .text_sm()
                    .font_family(CODE_FONT)
                    .child(div().text_color(c).child(">"))
                    .child(div().flex_1().min_w_0().child(l.text.clone()))
            }))
            .into_any_element()
    }

    fn timing_tab(&self, x: &Exchange, cx: &App) -> AnyElement {
        v_flex()
            .id("timing")
            .size_full()
            .overflow_y_scroll()
            .px_4()
            .pb_4()
            .gap_4()
            .child(waterfall(x, cx))
            .into_any_element()
    }
}

/// Each phase as a bar that starts where the previous one ended.
fn waterfall(x: &Exchange, cx: &App) -> Div {
    let k = skin(cx);
    let t = &x.timing;
    let total = t.total_ms.max(0.01);
    let phases: Vec<(String, f64, Hsla)> = if x.protocol == Protocol::Telnet {
        let mut v = vec![("Connect".to_owned(), t.connect_ms, k.hues[1])];
        let mut n = 0;
        for s in &x.steps {
            let sent = printable(&s.sent);
            let name = if sent.is_empty() {
                "Greeting".into()
            } else {
                n += 1;
                format!("{n}. {}", sent.trim())
            };
            v.push((name, s.total_ms, k.hues[if s.matched == Some(false) { 4 } else { 0 }]));
        }
        v
    } else {
        vec![
            ("DNS".into(), t.dns_ms, k.hues[5]),
            ("Connect + TLS".into(), t.connect_ms, k.hues[1]),
            ("Waiting".into(), t.wait_ms, k.hues[0]),
            ("Download".into(), t.download_ms, k.hues[2]),
        ]
    };
    let mut at = 0.0;
    let steps = x.steps.iter().map(|s| {
        v_flex()
            .gap_1()
            .p_3()
            .rounded(px(8.))
            .bg(k.raised)
            .text_sm()
            .font_family(CODE_FONT)
            .when(!s.sent.is_empty(), |d| {
                d.child(
                    h_flex()
                        .gap_2()
                        .child(icon(IconName::ArrowUp).xsmall().text_color(k.accent))
                        .child(div().flex_1().min_w_0().child(telnet(&s.sent, cx))),
                )
            })
            .child(
                h_flex()
                    .items_start()
                    .gap_2()
                    .child(icon(IconName::ArrowDown).xsmall().text_color(k.good))
                    .child(div().flex_1().min_w_0().child(telnet(&s.received, cx))),
            )
            .when_some(s.matched, |d, m| {
                let (i, c) = if m { (IconName::Check, k.good) } else { (IconName::X, k.bad) };
                d.child(h_flex().gap_2().text_color(c).child(icon(i).xsmall()).child(s.expect.clone()))
            })
    });
    v_flex()
        .w_full()
        .gap_2()
        .children(phases.into_iter().enumerate().map(|(i, (name, v, c))| {
            let start = ((at / total).min(1.0) as f32).min(0.995);
            let wide = ((v / total) as f32).clamp(0.004, 1.0 - start);
            let bar = div().absolute().h_full().left(relative(start)).w(relative(wide)).rounded(px(4.)).bg(c);
            let key = SharedString::from(format!("phase-{}-{i}", x.id));
            let bar = animate(key, 290, bar, cx, move |d, t| d.w(relative(wide * stagger(t, i))));
            at += v;
            h_flex()
                .gap_3()
                .text_sm()
                .child(div().w(rems(8.)).flex_none().truncate().text_color(k.muted).child(name))
                .child(div().flex_1().h(rems(0.7)).relative().rounded(px(4.)).bg(k.raised).child(bar))
                .child(div().w(rems(5.)).flex_none().text_right().child(ms(v)))
        }))
        .when_some(x.response.as_ref().filter(|r| !r.remote.is_empty()), |d, r| {
            d.child(
                h_flex()
                    .pt_2()
                    .gap_6()
                    .text_sm()
                    .text_color(k.muted)
                    .child(format!("Total {}", ms(t.total_ms)))
                    .child(format!("Server {}", r.remote))
                    .child(r.version.clone())
                    .when(x.protocol == Protocol::Http && t.connect_ms == 0.0, |d| {
                        d.child("Reused an open connection")
                    }),
            )
        })
        .children(steps)
}

/// Line breaks and indentation for XML and HTML that arrive on one line.
fn indent_markup(t: &str) -> String {
    if t.lines().count() > 5 {
        return t.to_owned();
    }
    let mut out = String::with_capacity(t.len() * 2);
    let mut depth = 0usize;
    let mut rest = t.trim();
    while !rest.is_empty() {
        let end = if rest.starts_with('<') {
            rest.find('>').map_or(rest.len(), |i| i + 1)
        } else {
            rest.find('<').unwrap_or(rest.len())
        };
        let (tok, tail) = rest.split_at(end);
        rest = tail;
        let tok = tok.trim();
        if tok.is_empty() {
            continue;
        }
        if tok.starts_with("</") {
            depth = depth.saturating_sub(1);
            // `<a>text</a>` stays on one line.
            if out.ends_with('\u{1}') {
                out.pop();
                out.push_str(tok);
                continue;
            }
        }
        if !tok.starts_with('<') && rest.starts_with("</") {
            out.push_str(tok);
            out.push('\u{1}');
            continue;
        }
        let empty_pair = tok.starts_with("</") && out.ends_with(&format!("<{}", &tok[2..]));
        if !empty_pair {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&"  ".repeat(depth));
        }
        out.push_str(tok);
        let opens = tok.starts_with('<') && !["</", "<?", "<!"].iter().any(|p| tok.starts_with(p));
        if opens && !tok.ends_with("/>") {
            depth += 1;
        }
    }
    out.replace('\u{1}', "")
}

pub fn save_file(name: &str, data: Vec<u8>, window: &mut Window, cx: &mut App) {
    let dir = std::env::home_dir().map(|h| h.join("Downloads")).filter(|d| d.is_dir()).unwrap_or_default();
    let rx = cx.prompt_for_new_path(&dir, Some(name));
    window
        .spawn(cx, async move |cx| {
            if let Ok(Ok(Some(p))) = rx.await {
                let r = std::fs::write(&p, data);
                let _ = cx.update(|w, cx| match r {
                    Ok(()) => toast_ok(format!("Saved {}", p.display()), w, cx),
                    Err(e) => toast_err(format!("Cannot save {}: {e}", p.display()), w, cx),
                });
            }
        })
        .detach();
}

/// One answer in a dialog, to read or to copy as a log.
pub fn popup(x: Rc<Exchange>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| {
        let mut v = ResponseView::new(window, cx);
        v.alone = true;
        v.show(x.clone(), cx);
        v
    });
    let st = state(cx);
    window.open_dialog(cx, move |d, window, cx| {
        let k = skin(cx);
        let saved = st.read(cx).saved(&x.request_id).cloned();
        let high = (window.viewport_size().height * 0.6).min(rems(36.).to_pixels(window.rem_size()));
        let x = x.clone();
        d.title(x.name.clone()).w(px(900.)).child(
            v_flex()
                .gap_3()
                .child(
                    div()
                        .h(high)
                        .rounded(px(10.))
                        .bg(k.well)
                        .border_1()
                        .border_color(k.border)
                        .overflow_hidden()
                        .child(view.clone()),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .when_some(saved, |d, r| {
                            d.child(Button::new("open").label("Open request").on_click(move |_, w, cx| {
                                w.close_dialog(cx);
                                let r = Box::new(r.clone());
                                state(cx).update(cx, |s, cx| s.go(Go::Request(r), cx));
                            }))
                        })
                        .child(
                            Button::new("copy")
                                .primary()
                                .icon(icon(IconName::Copy))
                                .label("Copy log")
                                .on_click(move |_, w, cx| {
                                    let text = transcript::full(&x, settings(cx).redact_logs);
                                    copy(text, "Full log", w, cx)
                                }),
                        ),
                ),
        )
    });
}

impl Render for ResponseView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(x) = self.x.clone() else {
            return div().into_any_element();
        };
        if self.stale {
            self.fill(window, cx);
        }
        if (self.tab == Tab::Tests && x.tests.is_empty() && x.console.is_empty())
            || (self.tab == Tab::Timing && self.example)
            || (matches!(self.tab, Tab::Headers | Tab::Sent) && x.protocol == Protocol::Telnet)
        {
            self.tab = Tab::Body;
        }
        let content = match self.tab {
            Tab::Sent => self.sent_tab(&x, cx),
            Tab::Body => self.body_tab(&x, cx),
            Tab::Headers => self.headers_tab(&x, cx),
            Tab::Tests => self.tests_tab(&x, cx),
            Tab::Timing => self.timing_tab(&x, cx),
            Tab::Log => v_flex()
                .size_full()
                .relative()
                .child(self.log.view(cx))
                // A popup has this button at its foot.
                .when(!self.alone, |d| {
                    d.child(
                        div().absolute().top_1().right_4().child(
                            Button::new("copy-log")
                                .primary()
                                .small()
                                .icon(icon(IconName::Copy))
                                .label("Copy log")
                                .on_click(
                                    cx.listener(|this, _, w, cx| copy(this.log.text(cx), "Full log", w, cx)),
                                ),
                        ),
                    )
                })
                .into_any_element(),
        };
        let key = SharedString::from(format!("{}-{:?}", x.id, self.tab));
        v_flex()
            .id("answer")
            .test_support()
            .size_full()
            .child(self.strip(&x, cx))
            .child(div().flex_1().min_h_0().child(reveal(key, v_flex().size_full().child(content), cx)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{ResponseView, Tab, popup};
    use api_er_core::Exchange;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, TestAppContext, px, size};
    use std::rc::Rc;

    #[gpui_kit::test]
    fn an_answer_on_its_own(cx: &mut TestAppContext) {
        let main = crate::window_tests::open("popup", cx);
        let x: Exchange = serde_json::from_value(serde_json::json!({
            "id": "x", "request_id": "r", "name": "Pay", "protocol": "http", "at": chrono::Local::now(),
            "sent": { "method": "POST", "url": "http://a/pay", "headers": [["A", "b"]], "body": "{\"n\":1}" },
            "timing": api_er_core::Timing::default(), "error": null,
            "response": api_er_core::Response { status: 200, body: b"{\"ok\":true}".into(), ..Default::default() },
        }))
        .unwrap();
        let x = Rc::new(x);
        let one = x.clone();
        cx.update_window(main, |_, window, cx| {
            popup(one, window, cx);
            (0..2).for_each(|_| window.render_frame(cx));
            assert!(window.find("answer").bounds().size.height > px(300.));
        })
        .unwrap();
        let mut view = None;
        let w = cx.open_window(size(px(900.), px(600.)), |window, cx| {
            let v = cx.new(|cx| {
                let mut v = ResponseView::new(window, cx);
                v.alone = true;
                v.show(x, cx);
                v
            });
            view = Some(v.clone());
            gpui_kit::base::Root::new(v, window, cx)
        });
        let view = view.unwrap();
        cx.update_window(w.into(), |_, window, cx| {
            for tab in [Tab::Sent, Tab::Body, Tab::Headers, Tab::Timing, Tab::Log] {
                view.update(cx, |v, _| v.tab = tab);
                window.render_frame(cx);
                assert_eq!(view.read(cx).tab, tab);
            }
            let v = view.read(cx);
            assert_eq!(v.sent.read(cx).value().to_string(), "{\n  \"n\": 1\n}");
            assert!(v.log.text(cx).contains("POST http://a/pay"));
        })
        .unwrap();
    }

    #[test]
    fn markup_is_indented() {
        let out = super::indent_markup("<?xml?><a><b x=\"1\">hi</b><c/></a>");
        assert_eq!(out, "<?xml?>\n<a>\n  <b x=\"1\">hi</b>\n  <c/>\n</a>");
    }
}
