//! Everything adjustable, one group at a time. Changes apply at once.

use crate::state::{Go, settings, state};
use crate::theme::ACCENTS;
use crate::ui::*;
use api_er_core::store::{Look, Mode, Settings, Tools};
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;

pub fn edit(cx: &mut App, f: impl FnOnce(&mut Settings)) {
    state(cx).update(cx, |s, cx| s.edit_settings(cx, f));
}

pub fn set_mode(m: Mode, cx: &mut App) {
    edit(cx, |s| {
        s.mode = m;
        s.tools = Tools::preset(m);
    });
}

/// System, light, dark.
pub fn look_picker(cx: &App) -> Div {
    segmented(
        "look",
        [(Look::System, "System".into()), (Look::Light, "Light".into()), (Look::Dark, "Dark".into())],
        settings(cx).look,
        cx,
        |v, _, cx| edit(cx, |s| s.look = v),
    )
}

/// A solid window, or one that lets what is behind it through.
pub fn window_picker(cx: &App) -> Div {
    segmented(
        "window",
        [(false, "Solid".into()), (true, "Frosted".into())],
        settings(cx).frosted,
        cx,
        |v, _, cx| edit(cx, |s| s.frosted = v),
    )
}

pub fn accent_picker(cx: &App) -> Div {
    let k = skin(cx);
    let now = settings(cx).accent.clone();
    h_flex().gap_2().flex_wrap().children(ACCENTS.iter().enumerate().map(move |(i, (name, d, l))| {
        let on = now == *name;
        let c: Hsla = rgb(if k.dark { *d } else { *l }).into();
        div()
            .id(("accent", i))
            .p(px(3.))
            .rounded_full()
            .border_2()
            .border_color(if on { c } else { c.opacity(0.) })
            .cursor_pointer()
            .child(div().size(rems(1.5)).rounded_full().bg(c))
            .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(*name).build(w, cx))
            .on_click(move |_, _, cx| edit(cx, |s| s.accent = (*name).into()))
    }))
}

fn hex(c: Hsla) -> String {
    let c = c.to_rgb();
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(c.r), byte(c.g), byte(c.b))
}

/// Any other colour: a swatch that opens a picker.
fn custom_accent(e: &Entity<ColorPickerState>, cx: &App) -> impl IntoElement + use<> {
    let k = skin(cx);
    let own = settings(cx).accent.starts_with('#');
    let named = ACCENTS.iter().map(|(_, d, l)| rgb(if k.dark { *d } else { *l }).into()).collect();
    h_flex()
        .p(px(3.))
        .rounded(px(9.))
        .border_2()
        .border_color(if own { k.accent } else { k.accent.opacity(0.) })
        .child(ColorPicker::new(e).icon(icon(IconName::Palette)).featured_colors(named))
        .id("own-accent")
        .test_support()
}

/// Two cards with a tiny drawing of the window each mode gives you.
pub fn mode_picker(cx: &App) -> Div {
    let k = skin(cx);
    let now = settings(cx).mode;
    let bar = |w: f32, c: Hsla| div().h(px(5.)).w(relative(w)).rounded_full().bg(c);
    let faint = k.muted.opacity(0.35);
    let sketch = move |power: bool| {
        let pane = || {
            v_flex()
                .flex_1()
                .h_full()
                .gap_1p5()
                .p_2()
                .rounded(px(6.))
                .bg(k.surface)
                .child(bar(0.8, k.accent.opacity(0.8)))
                .child(bar(0.55, faint))
                .child(bar(0.65, faint))
        };
        h_flex()
            .h(rems(6.))
            .w_full()
            .p_2()
            .gap_1p5()
            .items_stretch()
            .rounded(px(9.))
            .bg(k.bg)
            .child(
                v_flex()
                    .w(relative(0.24))
                    .gap_1p5()
                    .p_1p5()
                    .rounded(px(6.))
                    .bg(k.surface)
                    .children((0..if power { 5 } else { 3 }).map(|_| bar(1., faint))),
            )
            .child(
                v_flex()
                    .flex_1()
                    .gap_1p5()
                    .child(
                        h_flex()
                            .flex_1()
                            .gap_1p5()
                            .items_stretch()
                            .child(pane())
                            .when(power, |d| d.child(pane())),
                    )
                    .when(power, |d| {
                        d.child(
                            h_flex()
                                .h(rems(1.6))
                                .px_2()
                                .gap(px(3.))
                                .items_end()
                                .rounded(px(6.))
                                .bg(k.surface)
                                .children([0.3, 0.6, 0.45, 0.8, 0.55, 0.9, 0.7, 0.5].map(|h| {
                                    div().flex_1().h(relative(h)).rounded(px(1.5)).bg(k.hues[0].opacity(0.8))
                                })),
                        )
                    }),
            )
    };
    let card = |m: Mode, name: &'static str, line: &'static str| {
        let on = now == m;
        v_flex()
            .id(name)
            .flex_1()
            .min_w_0()
            .p_3()
            .gap_2()
            .rounded(px(12.))
            .border_2()
            .border_color(if on { k.accent } else { k.border })
            .cursor_pointer()
            .hover(|d| d.bg(k.raised))
            .child(sketch(m == Mode::Power))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
            .child(div().text_sm().text_color(k.muted).child(line))
            .on_click(move |_, _, cx| set_mode(m, cx))
    };
    h_flex()
        .gap_3()
        .items_stretch()
        .child(card(Mode::Simple, "Simple", "Send, look, smile. Nothing in the way."))
        .child(card(Mode::Power, "Power user", "Scripts, load tests, logs, telnet, split panes."))
}

#[derive(Clone, Copy, PartialEq)]
enum Group {
    Look,
    Editor,
    Tools,
    Requests,
    Secrets,
    Data,
}

const GROUPS: [(Group, &str, IconName); 6] = [
    (Group::Look, "Look", IconName::SunMoon),
    (Group::Editor, "Editor", IconName::Code),
    (Group::Tools, "Tools", IconName::WandSparkles),
    (Group::Requests, "Requests", IconName::Send),
    (Group::Secrets, "Secrets", IconName::EyeOff),
    (Group::Data, "Data", IconName::FolderOpen),
];

pub struct SettingsView {
    group: Group,
    scale: Entity<SliderState>,
    code: Entity<SliderState>,
    timeout: Entity<InputState>,
    proxy: Entity<InputState>,
    history: Entity<InputState>,
    accent: Entity<ColorPickerState>,
    _subs: Vec<Subscription>,
}

impl SettingsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let s = settings(cx).clone();
        let scale = cx.new(|_| SliderState::new().min(80.).max(160.).step(5.).default_value(s.scale * 100.));
        let code = cx.new(|_| SliderState::new().min(10.).max(20.).step(1.).default_value(s.code_size));
        let timeout = input(&(s.timeout_ms / 1000).to_string(), "0 waits forever", window, cx);
        let proxy = input(&s.proxy, "System default", window, cx);
        let history = input(&s.history_limit.to_string(), "200", window, cx);
        let now = skin(cx).accent;
        let accent = cx.new(|cx| ColorPickerState::new(window, cx).default_value(now));
        let on = |e: &Entity<InputState>, cx: &mut Context<Self>, f: fn(&mut Settings, &str)| {
            cx.subscribe(e, move |_, e, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let v = e.read(cx).value().trim().to_owned();
                    edit(cx, |s| f(s, &v));
                }
            })
        };
        let _subs = vec![
            on(&timeout, cx, |s, v| {
                if let Ok(n) = v.parse::<u64>() {
                    s.timeout_ms = n * 1000;
                }
            }),
            on(&proxy, cx, |s, v| s.proxy = v.into()),
            on(&history, cx, |s, v| {
                if let Ok(n) = v.parse() {
                    s.history_limit = n;
                }
            }),
            cx.subscribe(&accent, |_, _, ColorPickerEvent::Change(c): &ColorPickerEvent, cx| {
                if let Some(c) = *c {
                    edit(cx, |s| s.accent = hex(c));
                }
            }),
            // Scaling while dragging would move the slider under the pointer.
            cx.subscribe(&scale, |_, _, e: &SliderEvent, cx| {
                if let SliderEvent::Release(v) = e {
                    let v = v.start() / 100.;
                    edit(cx, |s| s.scale = v);
                }
            }),
            cx.subscribe(&code, |_, _, e: &SliderEvent, cx| {
                if let SliderEvent::Change(v) = e {
                    let v = v.start();
                    edit(cx, |s| s.code_size = v);
                }
            }),
            cx.observe_in(&state(cx), window, |this, _, w, cx| {
                let now = settings(cx).scale * 100.;
                if (this.scale.read(cx).value().start() - now).abs() > 0.5 {
                    this.scale.update(cx, |s, cx| s.set_value(now, w, cx));
                }
                // One of the named ones was clicked. The picker's own colour comes back a
                // little rounded, and setting that would fight the drag.
                let now = skin(cx).accent;
                if !settings(cx).accent.starts_with('#') && this.accent.read(cx).value() != Some(now) {
                    this.accent.update(cx, |a, cx| a.set_value(now, w, cx));
                }
                cx.notify();
            }),
        ];
        Self { group: Group::Look, scale, code, timeout, proxy, history, accent, _subs }
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = skin(cx);
        let s = settings(cx).clone();

        let row = |label: &'static str, el: AnyElement| {
            h_flex()
                .gap_4()
                .min_h(rems(2.))
                .child(div().w(rems(12.)).flex_none().text_sm().child(label))
                .child(div().flex_1().min_w_0().child(el))
        };
        fn toggle(id: &'static str, on: bool, f: fn(&mut Settings, bool)) -> AnyElement {
            Switch::new(id).checked(on).on_click(move |v, _, cx| edit(cx, |s| f(s, *v))).into_any_element()
        }
        let small = |e: &Entity<InputState>, unit: &'static str| {
            h_flex()
                .gap_2()
                .child(div().w(rems(6.)).child(Input::new(e).small()))
                .child(div().text_sm().text_color(k.muted).child(unit))
                .into_any_element()
        };
        let slider = |e: &Entity<SliderState>, v: String| {
            h_flex()
                .gap_3()
                .child(div().w(rems(14.)).child(Slider::new(e)))
                .child(div().text_sm().text_color(k.muted).child(v))
                .into_any_element()
        };
        type Pick = (&'static str, IconName, bool, fn(&mut Tools, bool));
        let t = s.tools;
        let tools: [Pick; 10] = [
            ("Scripts", IconName::Braces, t.scripts, |t, v| t.scripts = v),
            ("Runner", IconName::ListChecks, t.runner, |t, v| t.runner = v),
            ("Load tests", IconName::Gauge, t.load, |t, v| t.load = v),
            ("Logs", IconName::ScrollText, t.logs, |t, v| t.logs = v),
            ("Telnet", IconName::Plug, t.telnet, |t, v| t.telnet = v),
            ("Split panes", IconName::Columns2, t.panes, |t, v| t.panes = v),
            ("Console", IconName::SquareTerminal, t.console, |t, v| t.console = v),
            ("History", IconName::Clock, t.history, |t, v| t.history = v),
            ("Examples", IconName::BookOpen, t.examples, |t, v| t.examples = v),
            ("Request options", IconName::Settings2, t.request_options, |t, v| t.request_options = v),
        ];
        let dir = state(cx).read(cx).store.dir().to_path_buf();
        let page = v_flex().w_full().gap_3();
        let page = match self.group {
            Group::Look => page
                .child(row("Theme", h_flex().child(look_picker(cx)).into_any_element()))
                .child(row(
                    "Accent",
                    h_flex()
                        .gap_3()
                        .flex_wrap()
                        .child(accent_picker(cx))
                        .child(custom_accent(&self.accent, cx))
                        .into_any_element(),
                ))
                .child(row("Window", h_flex().child(window_picker(cx)).into_any_element()))
                .child(row("Interface size", slider(&self.scale, format!("{:.0}%", s.scale * 100.))))
                .child(row("Animations", toggle("anim", s.animations, |s, v| s.animations = v)))
                .child(row(
                    "Scroll fields on hover",
                    h_flex()
                        .gap_3()
                        .child(toggle("glide", s.glide, |s, v| s.glide = v))
                        .child(
                            div()
                                .text_sm()
                                .text_color(k.muted)
                                .child("Long text moves with the mouse over it"),
                        )
                        .into_any_element(),
                ))
                .when(crate::tray::THERE, |d| {
                    d.child(row(
                        "Keep running when closed",
                        h_flex()
                            .gap_3()
                            .child(toggle("tray", s.tray, |s, v| s.tray = v))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(k.muted)
                                    .child("With an icon beside the clock to open or quit it"),
                            )
                            .into_any_element(),
                    ))
                }),
            Group::Editor => page
                .child(row("Code size", slider(&self.code, format!("{:.0} px", s.code_size))))
                .child(row("Wrap long lines", toggle("wrap", s.wrap_lines, |s, v| s.wrap_lines = v)))
                .child(row(
                    "Response on the right",
                    toggle("side", s.side_by_side, |s, v| s.side_by_side = v),
                )),
            Group::Tools => page.child(mode_picker(cx)).child(h_flex().flex_wrap().gap_2().children(
                tools.into_iter().map(|(name, i, on, set)| {
                    h_flex()
                        .id(name)
                        .gap_2()
                        .px_3()
                        .py_1p5()
                        .rounded_full()
                        .text_sm()
                        .cursor_pointer()
                        .map(|d| {
                            if on { d.bg(k.accent.opacity(0.18)) } else { d.bg(k.raised).text_color(k.muted) }
                        })
                        .child(icon(i).small().text_color(if on { k.accent } else { k.muted }))
                        .child(name)
                        .on_click(move |_, _, cx| edit(cx, |s| set(&mut s.tools, !on)))
                }),
            )),
            Group::Requests => page
                .child(row("Give up after", small(&self.timeout, "seconds, 0 waits forever")))
                .child(row("Check certificates", toggle("tls", s.verify_tls, |s, v| s.verify_tls = v)))
                .child(row(
                    "Follow redirects",
                    toggle("redir", s.follow_redirects, |s, v| s.follow_redirects = v),
                ))
                .child(row("Proxy", Input::new(&self.proxy).small().into_any_element())),
            Group::Secrets => page
                .child(row(
                    "Eye beside variables",
                    h_flex()
                        .gap_3()
                        .child(toggle("eyes", s.secret_buttons, |s, v| s.secret_buttons = v))
                        .child(
                            div().text_sm().text_color(k.muted).child("Click it to make a variable secret"),
                        )
                        .into_any_element(),
                ))
                .child(row("Hide in copied logs", toggle("redact", s.redact_logs, |s, v| s.redact_logs = v))),
            Group::Data => page
                .child(row("Keep in history", small(&self.history, "requests")))
                .child(row(
                    "Your files",
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .text_color(k.muted)
                                .child(dir.display().to_string()),
                        )
                        .child(
                            Button::new("open")
                                .small()
                                .label("Open folder")
                                .on_click(move |_, _, cx| cx.open_with_system(&dir)),
                        )
                        .into_any_element(),
                ))
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("import")
                                .icon(icon(IconName::Download))
                                .label("Import")
                                .on_click(|_, _, cx| state(cx).update(cx, |s, cx| s.go(Go::Import, cx))),
                        )
                        .child(
                            Button::new("export")
                                .icon(icon(IconName::Upload))
                                .label("Export")
                                .on_click(|_, _, cx| state(cx).update(cx, |s, cx| s.go(Go::Export, cx))),
                        )
                        .child(
                            Button::new("again")
                                .ghost()
                                .label("Show the start screen")
                                .on_click(|_, _, cx| state(cx).update(cx, |s, cx| s.go(Go::Wizard, cx))),
                        ),
                ),
        };
        let nav =
            v_flex().w(rems(10.)).flex_none().h_full().p_3().gap_1().border_r_1().border_color(k.border);
        let nav = nav.children(GROUPS.map(|(g, name, i)| {
            let on = self.group == g;
            h_flex()
                .id(("group", g as usize))
                .gap_2()
                .px_3()
                .py_1p5()
                .rounded(px(8.))
                .text_sm()
                .cursor_pointer()
                .map(|d| {
                    if on {
                        d.bg(k.accent.opacity(0.16)).text_color(k.text)
                    } else {
                        d.text_color(k.muted).hover(|d| d.bg(k.raised).text_color(k.text))
                    }
                })
                .child(icon(i).small().text_color(if on { k.accent } else { k.muted }))
                .child(name)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.group = g;
                    cx.notify();
                }))
        }));
        let name = GROUPS.iter().find(|g| g.0 == self.group).map_or("", |g| g.1);
        h_flex().size_full().items_stretch().child(nav).child(
            // Its own id per group, so each keeps its own scroll position.
            div()
                .id(("settings", self.group as usize))
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_y_scroll()
                .child(
                    v_flex()
                        .max_w(rems(46.))
                        .p_6()
                        .gap_5()
                        .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(name))
                        .child(reveal(("page", self.group as usize), page, cx)),
                ),
        )
    }
}
