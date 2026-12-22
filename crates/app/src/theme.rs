//! Colours, accents and the animated switch between them.
//!
//! `Skin` is the whole palette. Everything else, including the component
//! library's theme, is derived from it, so a blend of two skins is a valid
//! frame of the light/dark or accent transition.

use crate::ui::*;
use api_er_core::store::{Look, Settings};
use gpui_kit::component::highlighter::HighlightTheme;
use gpui_kit::component::{Theme, ThemeMode, scroll};
use std::time::{Duration, Instant};

pub const UI_FONT: &str = "Figtree";
pub const CODE_FONT: &str = "JetBrains Mono";

/// Name, colour on dark, colour on light.
pub const ACCENTS: [(&str, u32, u32); 7] = [
    ("Lagoon", 0x35b6d1, 0x0f7f9b),
    ("Hibiscus", 0xf4647d, 0xd0304f),
    ("Mango", 0xf6a83c, 0xa96200),
    ("Pandan", 0x55c485, 0x1f7f4b),
    ("Orchid", 0xb78cf5, 0x7a48cf),
    ("Cobalt", 0x6c9bff, 0x2b5fd9),
    ("Pebble", 0x9fb0cc, 0x4b5a75),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Skin {
    /// Window backdrop, between the cards.
    pub bg: Hsla,
    /// Cards: panes, sidebar.
    pub surface: Hsla,
    /// A step down from a card: tab strips, code, the response, the sidebar.
    pub well: Hsla,
    /// Inputs, hovered rows, chips.
    pub raised: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    /// Text on top of `accent`.
    pub on_accent: Hsla,
    pub good: Hsla,
    pub warn: Hsla,
    pub bad: Hsla,
    /// Chart and method hues, colour-blind checked for each surface.
    pub hues: [Hsla; 6],
    pub dark: bool,
}

impl Global for Skin {}

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

fn accent_of(name: &str, dark: bool) -> Hsla {
    if let Some((_, d, l)) = ACCENTS.iter().find(|a| a.0 == name) {
        return c(if dark { *d } else { *l });
    }
    let hex = name.trim_start_matches('#');
    u32::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 6).map(c).unwrap_or(c(0x35b6d1))
}

impl Skin {
    pub fn new(dark: bool, accent: &str) -> Self {
        let accent = accent_of(accent, dark);
        // Relative luminance decides between dark and light text on the accent.
        let a = accent.to_rgb();
        let lum = 0.2126 * a.r.powf(2.2) + 0.7152 * a.g.powf(2.2) + 0.0722 * a.b.powf(2.2);
        let on_accent = if lum > 0.3 { c(0x101624) } else { c(0xffffff) };
        if dark {
            Self {
                bg: c(0x10151f),
                surface: c(0x212939),
                well: c(0x191f2d),
                raised: c(0x2e394e),
                border: c(0x3a4660),
                text: c(0xe9edf6),
                muted: c(0x9caac4),
                accent,
                on_accent,
                good: c(0x4fc98a),
                warn: c(0xf0b04a),
                bad: c(0xff7a85),
                hues: [0x3987e5, 0xd95926, 0x199e70, 0xc98500, 0xd55181, 0x9085e9].map(c),
                dark,
            }
        } else {
            Self {
                bg: c(0xd6dde8),
                surface: c(0xfafbfd),
                well: c(0xeff2f7),
                raised: c(0xe3e9f2),
                border: c(0xccd5e3),
                text: c(0x1b2437),
                muted: c(0x5b6982),
                accent,
                on_accent,
                good: c(0x1d8a55),
                warn: c(0xa86600),
                bad: c(0xcf3044),
                hues: [0x2a78d6, 0xeb6834, 0x1baf7a, 0xeda100, 0xe87ba4, 0x4a3aa7].map(c),
                dark,
            }
        }
    }

    fn blend(a: &Self, b: &Self, t: f32) -> Self {
        let m = |x: Hsla, y: Hsla| {
            let (x, y) = (x.to_rgb(), y.to_rgb());
            let l = |p: f32, q: f32| p + (q - p) * t;
            Hsla::from(Rgba { r: l(x.r, y.r), g: l(x.g, y.g), b: l(x.b, y.b), a: l(x.a, y.a) })
        };
        Self {
            bg: m(a.bg, b.bg),
            surface: m(a.surface, b.surface),
            well: m(a.well, b.well),
            raised: m(a.raised, b.raised),
            border: m(a.border, b.border),
            text: m(a.text, b.text),
            muted: m(a.muted, b.muted),
            accent: m(a.accent, b.accent),
            on_accent: m(a.on_accent, b.on_accent),
            good: m(a.good, b.good),
            warn: m(a.warn, b.warn),
            bad: m(a.bad, b.bad),
            hues: std::array::from_fn(|i| m(a.hues[i], b.hues[i])),
            dark: if t < 0.5 { a.dark } else { b.dark },
        }
    }

    pub fn method(&self, m: &str) -> Hsla {
        // Lifted on dark so small badges stay readable.
        let h = match m {
            "GET" => return self.good,
            "POST" => return self.warn,
            "PUT" => self.hues[0],
            "PATCH" => self.hues[5],
            "DELETE" => return self.bad,
            "TCP" => return self.accent,
            _ => return self.muted,
        };
        if self.dark { Hsla { l: (h.l + 0.14).min(0.8), ..h } } else { h }
    }

    pub fn status(&self, code: u16) -> Hsla {
        match code {
            200..=299 => self.good,
            300..=399 => self.accent,
            400..=499 => self.warn,
            _ => self.bad,
        }
    }
}

pub fn skin(cx: &App) -> Skin {
    *cx.global::<Skin>()
}

pub fn wants_dark(look: Look, cx: &App) -> bool {
    match look {
        Look::Light => false,
        Look::Dark => true,
        Look::System => {
            matches!(cx.window_appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark)
        }
    }
}

pub fn init(s: &Settings, cx: &mut App) {
    let skin = Skin::new(wants_dark(s.look, cx), &s.accent);
    cx.set_global(skin);
    install(skin, s, cx);
}

struct Fade(#[allow(dead_code)] Task<()>);
impl Global for Fade {}

/// Move to the look described by `s`, fading over a quarter of a second.
pub fn apply(s: &Settings, cx: &mut App) {
    let from = skin(cx);
    let to = Skin::new(wants_dark(s.look, cx), &s.accent);
    let s = s.clone();
    if from == to || !s.animations {
        cx.set_global(to);
        install(to, &s, cx);
        return;
    }
    let start = Instant::now();
    let task = cx.spawn(async move |cx| {
        loop {
            let t = (start.elapsed().as_secs_f32() / 0.28).min(1.0);
            let eased = t * t * (3.0 - 2.0 * t);
            cx.update(|cx| {
                let k = if t >= 1.0 { to } else { Skin::blend(&from, &to, eased) };
                cx.set_global(k);
                install(k, &s, cx);
            });
            if t >= 1.0 {
                break;
            }
            cx.background_executor().timer(Duration::from_millis(16)).await;
        }
    });
    cx.set_global(Fade(task));
}

/// Code colours, from the same palette as everything else.
fn syntax(k: &Skin) -> Option<gpui_kit::component::highlighter::SyntaxColors> {
    let lift = |h: Hsla| if k.dark { Hsla { l: (h.l + 0.16).min(0.82), ..h } } else { h };
    // Yellow and pink read poorly as thin text on white.
    let ink = |h: Hsla| if k.dark { lift(h) } else { Hsla { l: h.l.min(0.38), ..h } };
    let of = |h: Hsla| {
        let c = h.to_rgb();
        let b = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
        serde_json::json!({ "color": format!("#{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b)) })
    };
    let (blue, orange, pink, violet) =
        (of(ink(k.hues[0])), of(ink(k.hues[1])), of(ink(k.hues[4])), of(ink(k.hues[5])));
    let (text, muted, good, warn) = (of(k.text), of(k.muted), of(k.good), of(k.warn));
    serde_json::from_value(serde_json::json!({
        "comment": muted, "comment.doc": muted,
        "string": good, "string.escape": orange, "string.regex": orange, "string.special": orange,
        "number": warn, "boolean": orange, "constant": orange,
        "keyword": violet, "operator": muted, "preproc": violet,
        "function": blue, "constructor": blue, "tag": blue,
        "property": blue, "attribute": pink, "type": pink, "enum": pink,
        "variable": text, "variable.special": pink, "embedded": text,
        "punctuation": muted, "punctuation.bracket": muted, "punctuation.delimiter": muted,
        "punctuation.special": orange, "title": blue, "text.literal": good,
        "link_uri": blue, "link_text": blue,
    }))
    .ok()
}

/// Project a skin onto the component library.
fn install(k: Skin, s: &Settings, cx: &mut App) {
    let mode = if k.dark { ThemeMode::Dark } else { ThemeMode::Light };
    if Theme::global(cx).mode != mode {
        Theme::change(mode, None, cx);
    }
    let code_size = px(s.code_size * s.scale);
    let scale = s.scale;
    Theme::update(cx, |t| {
        t.font_family = UI_FONT.into();
        t.mono_font_family = CODE_FONT.into();
        t.font_size = px(15. * scale);
        t.mono_font_size = code_size;
        t.radius = px(7.);
        t.radius_lg = px(12.);
        t.shadow = false;
        t.scrollbar_mode = scroll::ScrollbarMode::Hover;

        let mut h: HighlightTheme = (*t.highlight_theme).clone();
        h.style.editor_background = Some(k.well);
        h.style.editor_gutter_background = Some(k.well);
        h.style.editor_foreground = Some(k.text);
        h.style.editor_line_number = Some(k.muted.opacity(0.55));
        h.style.editor_active_line_number = Some(k.text);
        h.style.editor_active_line = Some(k.raised.opacity(0.5));
        if let Some(syntax) = syntax(&k) {
            h.style.syntax = syntax;
        }
        t.highlight_theme = std::sync::Arc::new(h);

        let c = &mut t.colors;
        c.background = k.surface;
        c.foreground = k.text;
        c.border = k.border;
        c.input = k.border;
        c.window_border = k.border;
        c.muted = k.raised;
        c.muted_foreground = k.muted;
        c.accent = k.raised;
        c.accent_foreground = k.text;
        c.popover = k.surface;
        c.popover_foreground = k.text;
        c.primary = k.accent;
        c.primary_hover = k.accent.opacity(0.88);
        c.primary_active = k.accent.opacity(0.76);
        c.primary_foreground = k.on_accent;
        c.button_primary = c.primary;
        c.button_primary_hover = c.primary_hover;
        c.button_primary_active = c.primary_active;
        c.button_primary_foreground = k.on_accent;
        c.secondary = k.raised;
        c.secondary_hover = k.border;
        c.secondary_active = k.border;
        c.secondary_foreground = k.text;
        c.button = k.raised;
        c.button_hover = k.border;
        c.button_active = k.border;
        c.button_foreground = k.text;
        c.button_secondary = k.raised;
        c.button_secondary_hover = k.border;
        c.button_secondary_active = k.border;
        c.button_secondary_foreground = k.text;
        c.danger = k.bad;
        c.success = k.good;
        c.warning = k.warn;
        c.info = k.accent;
        c.ring = k.accent.opacity(0.55);
        c.caret = k.accent;
        c.selection = k.accent.opacity(0.28);
        c.link = k.accent;
        c.link_hover = k.accent;
        c.progress_bar = k.accent;
        c.slider_bar = k.accent;
        c.slider_thumb = k.on_accent;
        c.switch = k.border;
        c.title_bar = k.bg;
        c.title_bar_border = k.bg;
        c.list = k.surface;
        c.list_hover = k.raised;
        c.list_active = k.accent.opacity(0.16);
        c.scrollbar = k.surface.opacity(0.);
        c.scrollbar_thumb = k.muted.opacity(0.35);
        c.scrollbar_thumb_hover = k.muted.opacity(0.6);
        c.overlay = c.overlay.alpha(if k.dark { 0.55 } else { 0.3 });
        c.chart_grid = k.border.opacity(0.7);
        c.chart_1 = k.hues[0];
        c.chart_2 = k.hues[1];
        c.chart_3 = k.hues[2];
        c.chart_4 = k.hues[3];
        c.chart_5 = k.hues[4];
    });
}

#[cfg(test)]
mod tests {
    use super::{Skin, syntax};

    #[test]
    fn code_colours_are_accepted() {
        for dark in [true, false] {
            assert!(syntax(&Skin::new(dark, "Lagoon")).is_some());
        }
    }
}
