//! Short animations. Each one ends by itself, and none asks for another frame after that.

use super::surface;
use eframe::egui::{Id, Ui};
use std::hash::Hash;

/// Whether Windows shows animations.
pub(super) fn allowed() -> bool {
    surface::client_animations_enabled()
}

/// The CSS curve `cubic-bezier(x1, y1, x2, y2)`.
fn bezier([x1, y1, x2, y2]: [f64; 4], at: f64) -> f64 {
    let curve = |a: f64, b: f64, s: f64| {
        let r = 1.0 - s;
        3.0 * r * r * s * a + 3.0 * r * s * s * b + s * s * s
    };
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..20 {
        let middle = (low + high) / 2.0;
        if curve(x1, x2, middle) < at {
            low = middle;
        } else {
            high = middle;
        }
    }
    curve(y1, y2, (low + high) / 2.0)
}

fn ease_slide(at: f64) -> f64 {
    bezier([0.32, 1.18, 0.48, 1.0], at)
}

#[derive(Clone, Copy)]
struct Tween {
    from: f64,
    to: f64,
    start: f64,
    seconds: f64,
}

/// The value on its way to `to`. The first value under an id shows at once.
fn tween(ui: &Ui, id: Id, to: f64, seconds: f64, ease: fn(f64) -> f64, animated: bool) -> f64 {
    let now = ui.input(|input| input.time);
    let at = |tween: Tween| {
        let done = ((now - tween.start) / tween.seconds).clamp(0.0, 1.0);
        (done < 1.0).then(|| tween.from + (tween.to - tween.from) * ease(done))
    };
    let still = Tween {
        from: to,
        to,
        start: f64::NEG_INFINITY,
        seconds,
    };
    let tween = ui.data_mut(|data| {
        let tween = data.get_temp_mut_or(id, still);
        if !animated {
            *tween = still;
        } else if tween.to != to {
            *tween = Tween {
                from: at(*tween).unwrap_or(tween.to),
                to,
                start: now,
                seconds,
            };
        }
        *tween
    });
    let value = at(tween);
    if value.is_some() {
        ui.ctx().request_repaint();
    }
    value.unwrap_or(to)
}

/// The position of a marker that slides to its new place.
pub(super) fn slide(ui: &Ui, key: impl Hash + std::fmt::Debug, to: f32, animated: bool) -> f32 {
    let id = ui.scope_id().with(("slide", key));
    tween(ui, id, f64::from(to), 0.22, ease_slide, animated) as f32
}
