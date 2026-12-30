//! Short animations. Each one ends by itself, and none asks for another frame after that.

use super::surface;
use eframe::egui::emath::{Rot2, TSTransform};
use eframe::egui::layers::{GraphicLayers, PaintList, ShapeIdx};
use eframe::egui::{self, Color32, Context, Id, Pos2, Rect, Stroke, Ui, Vec2, vec2};
use std::hash::Hash;
use std::time::Duration;

/// How long bars take to reach their length.
const GROW: f64 = 0.42;

/// Whether Windows shows animations.
pub(super) fn allowed() -> bool {
    surface::client_animations_enabled()
}

/// Whether new usage may move. In a window behind others the new values show at once, so a
/// long session doesn't keep it drawing.
pub(super) fn watched(ui: &Ui) -> bool {
    allowed() && ui.input(|input| input.focused)
}

/// Whether something may move in a window that can be seen, also behind the one in use. Only for
/// short movements with long breaks between them.
pub(super) fn visible(ui: &Ui) -> bool {
    allowed() && ui.input(|input| input.viewport().visible() != Some(false))
}

/// The CSS curve `cubic-bezier(x1, y1, x2, y2)`.
pub(super) fn bezier([x1, y1, x2, y2]: [f64; 4], at: f64) -> f64 {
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

/// The CSS curve `ease-in-out`.
pub(super) fn ease_in_out(at: f64) -> f64 {
    bezier([0.42, 0.0, 0.58, 1.0], at)
}

fn ease_bar(at: f64) -> f64 {
    bezier([0.22, 1.0, 0.36, 1.0], at)
}

fn ease_out_quart(at: f64) -> f64 {
    1.0 - (1.0 - at).powi(4)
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

/// Counts to a new total. A total for another `scope`, such as another date range, takes
/// a little less time than new usage.
pub(super) fn count(
    ui: &Ui,
    id: Id,
    total: u128,
    scope: impl Hash + std::fmt::Debug,
    animated: bool,
) -> u128 {
    let scope = Id::unique(scope);
    let last = id.with("scope");
    let same = ui.data_mut(|data| {
        let same = data.get_temp::<Id>(last).is_none_or(|last| last == scope);
        data.insert_temp(last, scope);
        same
    });
    let seconds = if same { 1.0 } else { 0.8 };
    let target = total as f64;
    let shown = tween(ui, id, target, seconds, ease_out_quart, animated);
    if shown == target {
        total
    } else {
        shown.round() as u128
    }
}

/// Counts to a new amount of money.
pub(super) fn figure(ui: &Ui, id: &str, amount: f64, animated: bool) -> f64 {
    tween(ui, Id::unique(id), amount, 0.8, ease_out_quart, animated)
}

/// Draws a part of a card whose height glides to the new one when it shows another view.
pub(super) fn height<R>(
    ui: &mut Ui,
    id: &str,
    view: impl Hash,
    animated: bool,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    const TIME: f64 = 0.36;
    #[derive(Clone, Copy)]
    struct Glide {
        view: u64,
        /// What was drawn last, and the height of the contents then.
        drawn: f32,
        whole: f32,
        /// Where it began and when.
        from: Option<(f32, f64)>,
    }
    let id = ui.scope_id().with(id);
    let now = ui.input(|input| input.time);
    let view = egui::util::hash(view);
    let last = ui.data(|data| data.get_temp::<Glide>(id));
    let from = last.and_then(|last| match last.from {
        _ if !animated => None,
        _ if last.view != view => Some((last.drawn, now)),
        from => from.filter(|(_, start)| now - start < TIME),
    });
    let at = |whole: f32| match from {
        Some((from, start)) => {
            let part = bezier([0.4, 0.0, 0.2, 1.0], ((now - start) / TIME).min(1.0));
            from + (whole - from) * part as f32
        }
        None => whole,
    };
    let area = ui.available_rect_before_wrap();
    let mut inner = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(area));
    if from.is_some() {
        // What doesn't fit yet waits outside.
        let shown = at(last.map_or(0.0, |last| last.whole));
        let clip = area.with_max_y(area.top() + shown);
        inner.shrink_clip_rect(clip.expand2(vec2(8.0, 0.0)));
        ui.ctx().request_repaint();
    }
    let result = add(&mut inner);
    let whole = inner.min_rect().height();
    let drawn = at(whole);
    let size = vec2(inner.min_rect().width(), drawn);
    ui.advance_cursor_after_rect(Rect::from_min_size(area.min, size));
    let glide = Glide {
        view,
        drawn,
        whole,
        from,
    };
    ui.data_mut(|data| data.insert_temp(id, glide));
    result
}

/// Draws something out of focus by `blur` points, as many faint copies around its place.
/// `draw` gets the offset and the strength of each one.
pub(super) fn draw_soft(blur: f32, mut draw: impl FnMut(Vec2, f32)) {
    const COPIES: u8 = 13;
    if blur < 0.4 {
        draw(Vec2::ZERO, 1.0);
        return;
    }
    for copy in 0..COPIES {
        let part = (f32::from(copy) + 0.5) / f32::from(COPIES);
        let away = blur * (-2.0 * (1.0 - part).ln()).sqrt();
        // Each copy is a golden angle further around.
        draw(Vec2::angled(f32::from(copy) * 2.4) * away, 0.1);
    }
}

/// Every window counts its time from its own start.
fn view_opened(ctx: &Context) -> Id {
    Id::unique("view-opened").with(ctx.viewport_id())
}

/// Lets the bars of the view that just opened grow from nothing.
pub(super) fn open_view(ctx: &Context) {
    let now = ctx.input(|input| input.time);
    let id = view_opened(ctx);
    ctx.data_mut(|data| data.insert_temp(id, now));
}

/// The length of a bar, from 0 to 1. It grows as its view opens and follows new values.
pub(super) fn bar(ui: &Ui, key: impl Hash + std::fmt::Debug, length: f32, animated: bool) -> f32 {
    let id = ui.scope_id().with(("bar", key));
    let length = tween(ui, id, f64::from(length), GROW, ease_bar, animated);
    let opened = view_opened(ui.ctx());
    let opened = ui.data(|data| data.get_temp::<f64>(opened));
    let age = opened.map_or(1.0, |opened| (ui.input(|input| input.time) - opened) / GROW);
    if !animated || age >= 1.0 {
        return length as f32;
    }
    ui.ctx().request_repaint();
    (length * ease_bar(age.max(0.0))) as f32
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

/// How far a sheet that opened at the time `opened` still is from its place, as a part of its
/// height.
pub(super) fn away(ui: &Ui, opened: f64, animated: bool) -> f32 {
    let at = (ui.input(|input| input.time) - opened) / 0.25;
    if !animated || at >= 1.0 {
        return 0.0;
    }
    ui.ctx().request_repaint();
    (1.0 - bezier([0.32, 0.72, 0.0, 1.0], at.max(0.0))) as f32
}

/// The size and the glow of a mark that jumps once, `done` of the way through.
pub(super) fn flash(done: f64) -> (f32, f32) {
    const PEAK: f64 = 0.42;
    let (from, glow) = if done < PEAK {
        (0.86, ease_bar(done / PEAK))
    } else {
        (1.0, 1.0 - ease_bar((done - PEAK) / (1.0 - PEAK)))
    };
    ((from + (1.13 - from) * glow) as f32, glow as f32)
}

/// The position of a marker that slides to its new place.
pub(super) fn slide(ui: &Ui, key: impl Hash + std::fmt::Debug, to: f32, animated: bool) -> f32 {
    let id = ui.scope_id().with(("slide", key));
    tween(ui, id, f64::from(to), 0.22, ease_slide, animated) as f32
}

/// Draws a row of a list, which is the one at `place`. When it changes that place, it slides
/// there from the last one.
pub(super) fn reorder<R>(
    ui: &mut Ui,
    key: impl Hash + std::fmt::Debug,
    place: usize,
    row: impl FnOnce(&mut Ui) -> R,
) -> R {
    let id = ui.scope_id().with(("place", key));
    let place = place as f64;
    let from = tween(ui, id, place, 0.3, ease_bar, watched(ui));
    let shapes = |ui: &Ui| {
        let layer = ui.layer_id();
        let next = |layers: &GraphicLayers| layers.get(layer).map(PaintList::next_idx);
        ui.ctx().graphics(next).unwrap_or(ShapeIdx(0))
    };
    let (top, first) = (ui.cursor().top(), shapes(ui));
    let result = row(ui);
    if from != place {
        // It stays inside of the list on its way.
        let (clip, bottom) = (ui.clip_rect(), ui.cursor().top());
        let above = (clip.top() - top).min(0.0);
        let below = (clip.bottom() - bottom).max(0.0);
        let way = (from - place) as f32 * (bottom - top);
        let way = Vec2::new(0.0, way.clamp(above, below));
        let (layer, last) = (ui.layer_id(), shapes(ui));
        let slide = TSTransform::from_translation(way);
        let slid = |layers: &mut GraphicLayers| {
            layers.entry(layer).transform_range(first, last, slide);
        };
        ui.ctx().graphics_mut(slid);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_glides_to_the_height_of_another_view() {
        let ctx = egui::Context::default();
        let frame = |time: f64, view: u8, tall: f32, animated: bool| {
            let input = egui::RawInput {
                time: Some(time),
                ..Default::default()
            };
            let mut below = 0.0;
            let mut output = ctx.run_ui(input, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let top = ui.cursor().top();
                height(ui, "card", view, animated, |ui| {
                    ui.allocate_space(vec2(50.0, tall))
                });
                below = ui.cursor().top() - top;
            });
            output.textures_delta.clear();
            below
        };
        assert_eq!(frame(0.0, 0, 300.0, true), 300.0);
        // The same view follows its contents at once.
        assert_eq!(frame(0.1, 0, 280.0, true), 280.0);
        assert_eq!(frame(1.0, 1, 100.0, true), 280.0);
        let middle = frame(1.18, 1, 100.0, true);
        assert!((120.0..230.0).contains(&middle), "{middle}");
        // Another switch goes on from where it is.
        assert_eq!(frame(1.19, 0, 280.0, true).round(), middle.round());
        assert_eq!(frame(1.6, 0, 280.0, true), 280.0);
        assert_eq!(frame(2.0, 1, 100.0, false), 100.0);
    }
    use eframe::egui::{RawInput, ViewportId};

    /// Draws a frame at `time` and returns what it showed and when the next one is due.
    fn frame<T>(ctx: &Context, time: f64, mut show: impl FnMut(&Ui) -> T) -> (T, Duration) {
        let input = RawInput {
            time: Some(time),
            ..Default::default()
        };
        let mut shown = None;
        let mut output = ctx.run_ui(input, |ui| shown = Some(show(ui)));
        output.textures_delta.clear();
        let delay = output.viewport_output[&ViewportId::ROOT].repaint_delay;
        (shown.unwrap(), delay)
    }

    /// Lets egui finish its own first frames.
    fn settle(ctx: &Context, mut show: impl FnMut(&Ui)) {
        for index in 0..5 {
            frame(ctx, f64::from(index) * 0.01, &mut show);
        }
    }

    #[test]
    fn numbers_count_to_the_exact_total_and_stop() {
        let ctx = Context::default();
        let id = Id::unique("number");
        let show =
            |total: u128, scope: u8, animated| move |ui: &Ui| count(ui, id, total, scope, animated);
        assert_eq!(frame(&ctx, 0.0, show(100, 0, true)).0, 100);
        settle(&ctx, |ui| assert_eq!(show(100, 0, true)(ui), 100));

        // u64::MAX doesn't fit into the f64 the count uses on the way.
        let total = u128::from(u64::MAX);
        let mut last = 0;
        for index in 0..50 {
            let time = 1.0 + f64::from(index) * 0.02;
            let (shown, delay) = frame(&ctx, time, show(total, 0, true));
            assert!((last..total).contains(&shown), "{index}");
            assert_eq!(delay, Duration::ZERO);
            last = shown;
        }
        for time in [2.01, 2.02] {
            assert_eq!(frame(&ctx, time, show(total, 0, true)).0, total);
        }
        assert_eq!(frame(&ctx, 2.03, show(total, 0, true)).1, Duration::MAX);

        // Another date range takes 0.8 seconds.
        frame(&ctx, 3.0, show(50, 1, true));
        assert_ne!(frame(&ctx, 3.7, show(50, 1, true)).0, 50);
        assert_eq!(frame(&ctx, 3.81, show(50, 1, true)).0, 50);

        assert_eq!(frame(&ctx, 4.0, show(70, 1, false)).0, 70);
        assert_eq!(frame(&ctx, 4.1, show(70, 1, false)).1, Duration::MAX);
    }

    #[test]
    fn a_row_slides_to_its_new_place_and_keeps_its_controls_there() {
        if !allowed() {
            return;
        }
        let ctx = Context::default();
        let draw = |time, order: [&str; 2]| {
            let input = RawInput {
                time: Some(time),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                for (place, name) in order.into_iter().enumerate() {
                    reorder(ui, name, place, |ui| ui.label(name));
                }
            });
            output.textures_delta.clear();
            let tops = order.map(|name| {
                let text = output.shapes.iter().find_map(|shape| match &shape.shape {
                    eframe::egui::Shape::Text(text) if text.galley.text() == name => Some(text),
                    _ => None,
                });
                text.unwrap().pos.y
            });
            (
                tops,
                output.viewport_output[&ViewportId::ROOT].repaint_delay,
            )
        };
        for index in 0..5 {
            draw(f64::from(index) * 0.01, ["a", "b"]);
        }
        let ([first, second], _) = draw(1.0, ["a", "b"]);
        assert!(first < second);
        // At first both stay where they were, and then they have changed places.
        let ([b, a], delay) = draw(2.0, ["b", "a"]);
        let still = |now: f32, before: f32| (now - before).abs() < 0.01;
        assert!(still(a, first) && still(b, second), "{a} {b}");
        assert_eq!(delay, Duration::ZERO);
        draw(2.31, ["b", "a"]);
        assert_eq!(draw(2.4, ["b", "a"]).0, [first, second]);
    }

    #[test]
    fn nothing_moves_in_a_hidden_window() {
        for (minimized, shown) in [
            (Some(false), allowed()),
            (Some(true), false),
            (None, allowed()),
        ] {
            let mut input = RawInput::default();
            let window = input.viewports.entry(ViewportId::ROOT).or_default();
            (window.minimized, window.focused) = (minimized, Some(false));
            input.focused = false;
            let ctx = Context::default();
            let mut output = ctx.run_ui(input, |ui| assert_eq!(visible(ui), shown));
            output.textures_delta.clear();
        }
    }

    #[test]
    fn bars_grow_when_a_view_opens_and_stop() {
        let ctx = Context::default();
        let show = |animated| move |ui: &Ui| bar(ui, "bar", 0.5, animated);
        settle(&ctx, |ui| assert_eq!(show(true)(ui), 0.5));

        frame(&ctx, 1.0, |ui| open_view(ui.ctx()));
        let mut last = 0.0;
        for index in 0..20 {
            let time = 1.0 + f64::from(index) * 0.02;
            let (shown, delay) = frame(&ctx, time, show(true));
            assert!((last..=0.5).contains(&shown), "{index}: {shown}");
            assert_eq!(delay, Duration::ZERO);
            last = shown;
        }
        assert_eq!(frame(&ctx, 1.43, show(true)).0, 0.5);
        assert_eq!(frame(&ctx, 1.44, show(true)).1, Duration::MAX);

        frame(&ctx, 2.0, |ui| open_view(ui.ctx()));
        assert_eq!(frame(&ctx, 2.01, show(false)).0, 0.5);
        assert_eq!(frame(&ctx, 2.02, show(false)).1, Duration::MAX);
    }
}
