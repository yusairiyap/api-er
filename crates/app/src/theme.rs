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
    /// Window backdrop, between the cards. See-through when the window is frosted.
    pub bg: Hsla,
    /// The side panes: `well`, or see-through when the window is frosted.
    pub glass: Hsla,
    /// How much the frosted window blurs what is behind it, 0 to 2.
    pub blur: u8,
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
                glass: c(0x191f2d),
                blur: 0,
                well: c(0x191f2d),
                raised: c(0x2e394e),
                border: c(0x3a4660),
                // Short of white: thin light text on a dark card glares.
                text: c(0xd6dce9),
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
                glass: c(0xeff2f7),
                blur: 0,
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

    /// Let what is behind the window through. The request, code and answers stay solid, so
    /// they read the same over anything. `clash`: Windows is light and the app dark, or the
    /// other way round. Its glass then works against the text, so less of it shows.
    /// `clear` goes from 0 to 1. The side panes lie on top of the backdrop, so they are clearer.
    fn frost(self, clear: f32, blur: u8, clash: bool) -> Self {
        let clear = clear.clamp(0.05, 0.9);
        let solid = |c: f32| 1. - if clash { c * c } else { c };
        let (bg, glass) = (solid(clear), solid((clear * 1.25).min(0.95)));
        Self { bg: self.bg.alpha(bg), glass: self.glass.alpha(glass), blur: blur.min(2), ..self }
    }

    /// What to paint behind everything: nothing when the glass has the colour already.
    pub fn backdrop(&self) -> Hsla {
        if self.bg.a < 1. && crate::frost::TINTED { self.bg.alpha(0.) } else { self.bg }
    }

    fn of(s: &Settings, cx: &App) -> Self {
        let dark = wants_dark(s.look, cx);
        let k = Self::new(dark, &s.accent);
        if !s.frosted {
            return k;
        }
        k.frost(s.glass_clear, s.glass_blur, dark != wants_dark(Look::System, cx))
    }

    fn blend(a: &Self, b: &Self, t: f32) -> Self {
        let m = |x: Hsla, y: Hsla| {
            let (x, y) = (x.to_rgb(), y.to_rgb());
            let l = |p: f32, q: f32| p + (q - p) * t;
            Hsla::from(Rgba { r: l(x.r, y.r), g: l(x.g, y.g), b: l(x.b, y.b), a: l(x.a, y.a) })
        };
        Self {
            bg: m(a.bg, b.bg),
            glass: m(a.glass, b.glass),
            blur: b.blur,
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
    let skin = Skin::of(s, cx);
    cx.set_global(skin);
    install(skin, s, cx);
}

/// Take on a skin. The glass behind the window has its colour too, so both change together.
fn wear(from: Skin, k: Skin, s: &Settings, cx: &mut App) {
    cx.set_global(k);
    install(k, s, cx);
    if (from.bg, from.blur) != (k.bg, k.blur) {
        // Later: a click in the window may have led here, and it cannot be updated twice at once.
        cx.defer(move |cx| {
            for w in cx.windows() {
                let _ = w.update(cx, |_, w, _| crate::frost::backdrop(w, k.bg, k.blur, from.bg.a >= 1.));
            }
        });
    }
}

struct Fade(#[allow(dead_code)] Task<()>);
impl Global for Fade {}

/// Move to the look described by `s`, fading over a quarter of a second.
pub fn apply(s: &Settings, cx: &mut App) {
    let from = skin(cx);
    let to = Skin::of(s, cx);
    let s = s.clone();
    if from == to || !s.animations {
        wear(from, to, &s, cx);
        return;
    }
    let start = Instant::now();
    let task = cx.spawn(async move |cx| {
        loop {
            let t = (start.elapsed().as_secs_f32() / 0.28).min(1.0);
            let eased = t * t * (3.0 - 2.0 * t);
            cx.update(|cx| {
                let k = if t >= 1.0 { to } else { Skin::blend(&from, &to, eased) };
                wear(skin(cx), k, &s, cx);
            });
            if t >= 1.0 {
                break;
            }
            cx.background_executor().timer(Duration::from_millis(16)).await;
        }
    });
    cx.set_global(Fade(task));
}

/// Code colours: the ones Postman and VS Code use, so code looks familiar.
fn syntax(k: &Skin) -> Option<gpui_kit::component::highlighter::SyntaxColors> {
    let pick = |dark: &str, light: &str| serde_json::json!({ "color": if k.dark { dark } else { light } });
    let key = pick("#9cdcfe", "#0451a5");
    let string = pick("#ce9178", "#a31515");
    let escape = pick("#d7ba7d", "#c0392b");
    let number = pick("#b5cea8", "#098658");
    let word = pick("#569cd6", "#0000ff");
    let call = pick("#dcdcaa", "#795e26");
    let kind = pick("#4ec9b0", "#267f99");
    let comment = pick("#7ca668", "#008000");
    let plain = pick("#d4d4d4", "#24292f");
    serde_json::from_value(serde_json::json!({
        "comment": comment, "comment.doc": comment,
        "string": string, "string.escape": escape, "string.regex": escape, "string.special": escape,
        "number": number, "boolean": word, "constant": word,
        "keyword": word, "operator": plain, "preproc": word,
        "function": call, "constructor": kind, "tag": word,
        "property": key, "attribute": key, "type": kind, "enum": kind,
        "variable": plain, "variable.special": word, "embedded": plain,
        "punctuation": plain, "punctuation.bracket": plain, "punctuation.delimiter": plain,
        "punctuation.special": word, "title": word, "text.literal": string,
        "link_uri": key, "link_text": key,
    }))
    .ok()
}

/// Project a skin onto the component library.
fn install(k: Skin, s: &Settings, cx: &mut App) {
    // Dialogs, menus and messages move by themselves, unless told otherwise.
    use gpui_kit::base::{ReduceMotionPreference, set_reduce_motion_preference};
    let motion = if s.animations { ReduceMotionPreference::System } else { ReduceMotionPreference::Reduce };
    set_reduce_motion_preference(motion, cx);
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
    fn frost_leaves_the_work_solid() {
        for dark in [true, false] {
            for clash in [true, false] {
                let mut last = 1.;
                for clear in [0., 0.4, 0.7, 1.] {
                    let k = Skin::new(dark, "Lagoon").frost(clear, 9, clash);
                    // Always a little see-through, and more so with every step.
                    assert!(k.bg.a < last && k.bg.a > 0. && k.glass.a < 1. && k.glass.a > 0.);
                    assert_eq!((k.surface.a, k.well.a, k.raised.a, k.text.a), (1., 1., 1., 1.));
                    assert_eq!(k.blur, 2);
                    last = k.bg.a;
                }
            }
        }
    }

    #[test]
    fn code_colours_are_accepted() {
        for dark in [true, false] {
            assert!(syntax(&Skin::new(dark, "Lagoon")).is_some());
        }
    }
}
