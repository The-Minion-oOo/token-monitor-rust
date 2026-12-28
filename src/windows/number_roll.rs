//! A number whose changed digits roll away while the new ones roll in, from left to right.
//! The curves are those of `tokenNumberAnimation.js` in Javis's app.

use super::display_options::{Numbers, Options};
use super::motion::{self, draw_soft};
use eframe::egui::emath::TSTransform;
use eframe::egui::{Color32, Galley, Id, Pos2, Rect, Shape, Ui, epaint::TextShape, vec2};
use std::hash::Hash;
use std::sync::Arc;

/// How long one digit moves, in seconds.
pub(super) const GLYPH: f64 = 0.65;

/// How long the change takes to cross new usage from left to right.
pub(super) const WAVE: f64 = 0.15;

/// The same for another date range, for each em and at most.
const SWEEP: [f64; 2] = [0.032, 0.25];

pub(super) struct Reading<'a> {
    pub(super) id: Id,
    pub(super) value: u128,
    pub(super) text: &'a str,
}

#[derive(Clone)]
struct State {
    value: u128,
    text: String,
    scope: Id,
    /// When it was last on screen, counted in frames.
    pass: u64,
    roll: Option<Roll>,
}

#[derive(Clone)]
struct Roll {
    from: String,
    start: f64,
    rising: bool,
    sweep: bool,
}

/// Where a glyph is, `seconds` after it began to move.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Frame {
    /// In font sizes, like `blur`.
    drop: f32,
    scale: f32,
    opacity: f32,
    blur: f32,
}

/// A spring that ends at 1. `damping` below 1 lets it swing over.
fn spring(seconds: f64, damping: f64, period: f64) -> f64 {
    let speed = std::f64::consts::TAU / period;
    let fade = (-damping * speed * seconds).exp();
    if damping >= 1.0 {
        return 1.0 - (1.0 + speed * seconds) * fade;
    }
    let swing = speed * (1.0 - damping * damping).sqrt();
    let (sin, cos) = (swing * seconds).sin_cos();
    1.0 - fade * (cos + damping * speed / swing * sin)
}

/// `ink` is the height of a digit in font sizes.
fn frame(seconds: f64, leaves: bool, digit: bool, rising: bool, ink: f64) -> Frame {
    let seconds = seconds.max(0.0);
    let done = seconds >= GLYPH;
    let at = |damping, period| match done {
        true => 1.0,
        false => spring(seconds, damping, period),
    };
    let (position, body) = (at(0.55, 0.353), at(1.0, 0.278));
    let travel = if rising { 0.59375 } else { -0.59375 } * ink;
    let [drop, scale, opacity, blur] = if leaves {
        let blur = at(1.0, 0.22).min(1.0);
        [-travel * position, 1.0 - 0.6015625 * body, 1.0 - body, blur]
    } else {
        let blur = 1.0 - at(0.91, 0.398).min(1.0);
        let scale = 0.3984375 + 0.6015625 * body;
        [travel * (1.0 - position), scale, body, blur]
    };
    let [drop, scale, opacity, blur] = [
        drop,
        if digit { scale } else { 1.0 },
        opacity,
        blur * 0.16 * ink,
    ]
    .map(|x| x as f32);
    Frame {
        drop,
        scale,
        opacity,
        blur,
    }
}

/// Position and opacity for glyphs on a native readout.
pub(super) fn native_frame(seconds: f64, leaves: bool, digit: bool, rising: bool) -> (f32, f32) {
    let frame = frame(seconds, leaves, digit, rising, 0.72);
    (frame.drop, frame.opacity)
}

/// Whether new numbers roll here. In a window behind others they show at once.
pub(super) fn rolls(ui: &Ui) -> bool {
    Options::of(ui.ctx()).numbers == Numbers::Roll && motion::watched(ui)
}

/// Paints the number while it rolls, and returns whether it did. A number for another
/// `scope`, such as another date range, takes a little longer. `place` says where a text of
/// that size begins.
pub(super) fn show(
    ui: &Ui,
    reading: &Reading<'_>,
    scope: impl Hash + std::fmt::Debug,
    color: Color32,
    animated: bool,
    layout: impl Fn(&str) -> Arc<Galley>,
    place: impl Fn(&Galley) -> Pos2,
) -> bool {
    let now = ui.input(|input| input.time);
    let Some(roll) = follow(ui, reading, Id::unique(scope), animated, now) else {
        return false;
    };
    let same = roll.from.chars().zip(reading.text.chars());
    let same = same.take_while(|(from, to)| from == to).count();
    let zero = layout("0");
    let size = zero.job.sections[0].format.font_id.size;
    let ink = f64::from(zero.mesh_bounds.height() / size);
    // Each glyph with the text it belongs to and its place in it.
    let glyphs = |text: &str| {
        let whole = layout(text);
        let start = place(&whole);
        let mut places = Vec::new();
        if let Some(row) = whole.rows.first() {
            for glyph in &row.glyphs {
                places.push((glyph.chr, start + vec2(row.pos.x + glyph.pos.x, 0.0)));
            }
        }
        (Rect::from_min_size(start, whole.size()), places)
    };
    let (old, new) = (glyphs(&roll.from), glyphs(reading.text));
    let changed = [&old, &new].map(|(_, places)| places.get(same..).unwrap_or_default());
    let xs = || changed.into_iter().flatten().map(|(_, at)| at.x);
    let first = xs().fold(f32::INFINITY, f32::min);
    let span = xs().fold(f32::NEG_INFINITY, f32::max) - first;
    let delay = |x: f32| {
        let away = f64::from(x - first);
        match roll.sweep {
            true => (SWEEP[0] * away / f64::from(size)).min(SWEEP[1]),
            false => WAVE * away / f64::from(span.max(1.0)),
        }
    };
    let seconds = now - roll.start;
    if seconds >= GLYPH + delay(first + span) {
        ui.data_mut(|data| {
            if let Some(state) = data.get_temp_mut_or_default::<Option<State>>(reading.id) {
                state.roll = None;
            }
        });
        return false;
    }
    ui.ctx().request_repaint();
    let area = old.0.union(new.0).expand2(vec2(size, size * 0.12));
    let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(area));
    for (chr, at) in new.1.iter().take(same) {
        painter.galley(*at, layout(&chr.to_string()), color);
    }
    for (places, leaves) in changed.into_iter().zip([true, false]) {
        for &(chr, at) in places {
            let seconds = seconds - delay(at.x);
            let digit = chr.is_ascii_digit();
            let frame = frame(seconds, leaves, digit, roll.rising, ink);
            if frame.opacity < 0.004 {
                continue;
            }
            let glyph = layout(&chr.to_string());
            let center = at + glyph.size() / 2.0;
            let move_by = center.to_vec2() * (1.0 - frame.scale) + vec2(0.0, frame.drop * size);
            draw_soft(frame.blur * size, |offset, strength| {
                let shape = TextShape::new(at, glyph.clone(), color);
                let mut shape = Shape::from(shape.with_opacity_factor(frame.opacity * strength));
                shape.transform(TSTransform::new(move_by + offset, frame.scale));
                painter.add(shape);
            });
        }
    }
    true
}

/// Remembers the number and starts to roll when another one takes its place on screen.
fn follow(ui: &Ui, reading: &Reading<'_>, scope: Id, animated: bool, now: f64) -> Option<Roll> {
    let pass = ui.ctx().cumulative_pass_nr();
    ui.data_mut(|data| {
        let slot = data.get_temp_mut_or_default::<Option<State>>(reading.id);
        let stayed = |state: &State| state.pass + 1 >= pass;
        let fresh = |roll| State {
            value: reading.value,
            text: reading.text.to_owned(),
            scope,
            pass,
            roll,
        };
        match slot {
            Some(state) if animated && state.text == reading.text => {
                (state.scope, state.pass) = (scope, pass);
            }
            Some(state) if animated && stayed(state) => {
                let roll = Roll {
                    from: std::mem::take(&mut state.text),
                    start: now,
                    rising: reading.value >= state.value,
                    sweep: state.scope != scope,
                };
                *state = fresh(Some(roll));
            }
            _ => *slot = Some(fresh(None)),
        }
        slot.as_ref().and_then(|state| state.roll.clone())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{self, FontId, RawInput};

    #[test]
    fn a_digit_comes_from_below_and_the_old_one_leaves_upward() {
        let start = frame(0.0, false, true, true, 0.72);
        assert!((start.drop - 0.4275).abs() < 1e-4 && (start.scale - 0.3984).abs() < 1e-3);
        assert_eq!(start.opacity, 0.0);
        let rest = Frame {
            drop: 0.0,
            scale: 1.0,
            opacity: 1.0,
            blur: 0.0,
        };
        assert_eq!(frame(GLYPH, false, true, true, 0.72), rest);
        assert_eq!(frame(0.0, true, true, true, 0.72), rest);
        let gone = frame(GLYPH, true, true, true, 0.72);
        assert!(gone.drop < 0.0 && gone.opacity == 0.0);
        // A comma keeps its size, and a smaller number moves the other way.
        assert_eq!(frame(0.1, false, false, true, 0.72).scale, 1.0);
        assert!(frame(0.0, false, true, false, 0.72).drop < 0.0);
    }

    #[test]
    fn a_number_rolls_once_when_it_changes() {
        let ctx = egui::Context::default();
        let run = |time, value: u128, animated| {
            let mut rolled = false;
            let input = RawInput {
                time: Some(time),
                ..RawInput::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let text = value.to_string();
                let reading = Reading {
                    id: Id::unique("roll"),
                    value,
                    text: &text,
                };
                let layout = |text: &str| {
                    let font = FontId::proportional(30.0);
                    ui.painter()
                        .layout_no_wrap(text.to_owned(), font, Color32::WHITE)
                };
                let place = |_: &Galley| Pos2::new(20.0, 20.0);
                rolled = show(ui, &reading, "day", Color32::WHITE, animated, layout, place);
            });
            output.textures_delta.clear();
            rolled
        };
        assert!(!run(0.0, 1200, true));
        assert!(run(1.0, 1250, true));
        assert!(run(1.5, 1250, true));
        assert!(!run(2.0, 1250, true));
        assert!(!run(3.0, 1300, false));
        assert!(!run(3.1, 1300, true));
    }
}
