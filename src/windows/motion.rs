//! Short animations. Each one ends by itself, and none asks for another frame after that.

use super::surface;
use eframe::egui::emath::Rot2;
use eframe::egui::{Color32, Id, Pos2, Stroke, Ui, Vec2};
use std::hash::Hash;
use std::time::Duration;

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

/// The CSS curve `ease`.
fn ease(at: f64) -> f64 {
    bezier([0.25, 0.1, 0.25, 1.0], at)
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

/// The angle of an arrow that turns over while something is open.
pub(super) fn turn(ui: &Ui, id: Id, open: bool, animated: bool) -> f32 {
    let to = if open { std::f64::consts::PI } else { 0.0 };
    tween(ui, id.with("turn"), to, 0.14, ease, animated) as f32
}

/// Eight spokes that fade around the circle and turn one spoke at a time.
pub(super) fn spinner(ui: &Ui, center: Pos2, size: f32, color: Color32, animated: bool) {
    const STEP: f64 = 0.9 / 8.0;
    const FADE: [f32; 8] = [0.12, 0.16, 0.22, 0.30, 0.44, 0.62, 0.78, 0.95];
    let step = if animated {
        let time = ui.input(|input| input.time);
        ui.ctx()
            .request_repaint_after(Duration::from_secs_f64(STEP - time % STEP));
        (time / STEP) as usize % 8
    } else {
        0
    };
    let scale = size / 11.0;
    for (spoke, fade) in FADE.into_iter().enumerate() {
        let turn = Rot2::from_angle((spoke + step) as f32 * std::f32::consts::FRAC_PI_4);
        let end = |far: f32| center + turn * Vec2::new(0.0, -far * scale);
        let stroke = Stroke::new(1.3 * scale, color.gamma_multiply(fade));
        ui.painter().line_segment([end(2.0), end(4.75)], stroke);
    }
}

/// How far something has faded in.
pub(super) fn fade(ui: &Ui, id: Id, shown: bool, animated: bool) -> f32 {
    let to = f64::from(u8::from(shown));
    tween(ui, id.with("fade"), to, 0.18, ease, animated) as f32
}

/// The size and the glow of a mark that jumps once, `done` of the way through.
pub(super) fn flash(done: f64) -> (f32, f32) {
    const PEAK: f64 = 0.42;
    let ease = |at| bezier([0.22, 1.0, 0.36, 1.0], at);
    let (from, glow) = if done < PEAK {
        (0.86, ease(done / PEAK))
    } else {
        (1.0, 1.0 - ease((done - PEAK) / (1.0 - PEAK)))
    };
    ((from + (1.13 - from) * glow) as f32, glow as f32)
}

/// The position of a marker that slides to its new place.
pub(super) fn slide(ui: &Ui, key: impl Hash + std::fmt::Debug, to: f32, animated: bool) -> f32 {
    let id = ui.scope_id().with(("slide", key));
    tween(ui, id, f64::from(to), 0.22, ease_slide, animated) as f32
}
