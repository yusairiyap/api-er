//! The dash in "api-er". It is flat at rest, ripples while a request is on its
//! way, and bends into a smile or a frown when the answer arrives.

use crate::ui::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mood {
    Idle,
    Busy,
    Happy,
    Meh,
    Sad,
}

impl Mood {
    pub fn of(x: &api_er_core::Exchange) -> Self {
        if x.ok() {
            Mood::Happy
        } else if x.error.is_none() && (1..500).contains(&x.status()) {
            Mood::Meh
        } else {
            Mood::Sad
        }
    }

    fn bend(self) -> f32 {
        match self {
            Mood::Happy => 1.0,
            Mood::Sad => -0.9,
            _ => 0.0,
        }
    }
}

fn dash(bend: f32, wave: Option<f32>, color: Hsla, width: Rems, thick: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |b, _, window, _| {
            let w = f32::from(b.size.width) - thick;
            let mid = b.center().y;
            let left = b.left() + px(thick / 2.);
            let mut p = PathBuilder::stroke(px(thick)).with_style(PathStyle::Stroke(StrokeOptions {
                line_width: thick,
                line_cap: LineCap::Round,
                ..Default::default()
            }));
            const N: usize = 24;
            for i in 0..=N {
                let t = i as f32 / N as f32;
                let y = match wave {
                    Some(phase) => {
                        let fade = (t * std::f32::consts::PI).sin();
                        ((t * 1.6 - phase) * std::f32::consts::TAU).sin() * w * 0.11 * fade
                    }
                    // A parabola centred on the line, so the dash bends in place.
                    None => bend * w * 0.36 * (4. * t * (1. - t) - 0.5),
                };
                let at = point(left + px(t * w), mid + px(y));
                if i == 0 { p.move_to(at) } else { p.line_to(at) }
            }
            if let Ok(path) = p.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(width)
    .h(width * 0.6)
    .flex_none()
}

/// `key` identifies the event being reacted to, so each answer animates once.
pub fn mood(key: impl Into<SharedString>, m: Mood, width: f32, cx: &App) -> AnyElement {
    let k = skin(cx);
    let color = match m {
        Mood::Idle => k.muted,
        Mood::Busy => k.accent,
        Mood::Happy => k.good,
        Mood::Meh => k.warn,
        Mood::Sad => k.bad,
    };
    let (w, thick) = (rems(width), (width * 2.6).max(2.));
    let animate = crate::state::state(cx).read(cx).settings.animations;
    let id = ElementId::Name(format!("mood-{}-{m:?}", key.into()).into());
    match m {
        Mood::Busy if animate => div()
            .with_animation(id, Animation::new(Duration::from_millis(900)).repeat(), move |d, t| {
                d.child(dash(0., Some(t), color, w, thick))
            })
            .into_any_element(),
        Mood::Happy | Mood::Sad if animate => div()
            .with_animation(id, Animation::new(Duration::from_millis(520)), move |d, t| {
                // Overshoot, then settle.
                let s = 1. + 2.2 * (t - 1.).powi(3) + 1.2 * (t - 1.).powi(2);
                d.child(dash(m.bend() * s, None, color, w, thick))
            })
            .into_any_element(),
        _ => dash(m.bend(), None, color, w, thick).into_any_element(),
    }
}

/// Wordmark: api - er, with a live dash.
pub fn wordmark(size: f32, m: Mood, key: impl Into<SharedString>, cx: &App) -> Div {
    h_flex()
        .items_center()
        .text_size(rems(size))
        .font_weight(FontWeight::BOLD)
        .text_color(skin(cx).text)
        .child("api")
        .child(div().px(rems(size * 0.12)).pt(rems(size * 0.12)).child(mood(key, m, size * 0.62, cx)))
        .child("er")
}
