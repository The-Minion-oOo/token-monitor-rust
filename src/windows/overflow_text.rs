//! One line of text that fades where it's cut off, and scrolls to its end under the pointer.

use super::motion;
use eframe::egui::{
    Galley, Id, Rect, Response, RichText, Role, Sense, TextStyle, TextWrapMode, Ui, WidgetInfo,
    WidgetText, pos2,
};
use std::sync::Arc;
use std::time::Duration;

/// How long the pointer rests on the text before it moves.
const DELAY: f64 = 0.24;
/// Points per second, slow enough to read a long title.
const SPEED: f64 = 100.0;
const FADE: f32 = 24.0;

/// Draws colored `text` in the middle of `rect`.
pub(super) fn show(ui: &Ui, rect: Rect, text: RichText) -> Response {
    let name = text.text().to_owned();
    let response = inside(ui, rect, text);
    response.widget_info(|| WidgetInfo::labeled(Role::Label, ui.is_enabled(), &name));
    response
}

/// How wide `text` is when nothing is cut off.
pub(super) fn width(ui: &Ui, text: &RichText) -> f32 {
    WidgetText::from(text.clone())
        .into_galley(
            ui,
            Some(TextWrapMode::Extend),
            f32::INFINITY,
            TextStyle::Body,
        )
        .size()
        .x
}

/// The same for text inside a widget that already has a name for screen readers.
pub(super) fn inside(ui: &Ui, rect: Rect, text: RichText) -> Response {
    draw(ui, rect, text, motion::allowed()).0
}

/// Also returns how far the text has moved.
fn draw(ui: &Ui, rect: Rect, text: RichText, animated: bool) -> (Response, f32) {
    let full = text.text().to_owned();
    let mut galley = WidgetText::from(text).into_galley(
        ui,
        Some(TextWrapMode::Extend),
        f32::INFINITY,
        TextStyle::Body,
    );
    let id = ui
        .scope_id()
        .with(("overflow-text", &full, rect.top().to_bits()));
    let mut response = ui.interact(rect, id, Sense::hover());
    let hidden = galley.size().x - rect.width();
    let mut moved = 0.0;
    if hidden > 1.0 {
        if animated {
            moved = scroll(ui, id, ui.rect_contains_pointer(rect), hidden);
        } else {
            response = response.on_hover_text(full);
        }
        if hidden - moved > 1.0 {
            fade(Arc::make_mut(&mut galley), moved + rect.width());
        }
    }
    let at = pos2(rect.left() - moved, rect.center().y - galley.size().y / 2.0);
    let color = ui.visuals().text_color();
    ui.painter()
        .with_clip_rect(ui.clip_rect().intersect(rect))
        .galley(at, galley, color);
    (response, moved)
}

/// The text waits, moves until its end shows, and stays there until the pointer leaves.
fn scroll(ui: &Ui, id: Id, hovered: bool, hidden: f32) -> f32 {
    if !hovered {
        ui.data_mut(|data| data.remove::<f64>(id));
        return 0.0;
    }
    let now = ui.input(|input| input.time);
    let since = ui.data_mut(|data| *data.get_temp_mut_or(id, now));
    let moving = now - since - DELAY;
    if moving < 0.0 {
        ui.ctx()
            .request_repaint_after(Duration::from_secs_f64(-moving));
        return 0.0;
    }
    let done = moving / (f64::from(hidden) / SPEED).max(0.24);
    if done >= 1.0 {
        return hidden;
    }
    ui.ctx().request_repaint();
    hidden * done as f32
}

/// Fades the glyphs out before `end`.
fn fade(galley: &mut Galley, end: f32) {
    for row in &mut galley.rows {
        let left = row.pos.x;
        for vertex in &mut Arc::make_mut(&mut row.row).visuals.mesh.vertices {
            let strength = ((end - left - vertex.pos.x) / FADE).clamp(0.0, 1.0);
            vertex.color = vertex.color.gamma_multiply(strength);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{self, Color32, Event, Pos2, Shape, ViewportId, vec2};

    const TEXT: &str = "a-very-long-model-name-that-does-not-fit-into-this-row";

    struct Line {
        ctx: egui::Context,
        time: f64,
        at: Option<Pos2>,
        width: f32,
        animated: bool,
    }

    impl Line {
        /// Returns how far the text moved, when it wants the next frame, and the shapes.
        fn frame(&mut self, wait: f64, at: Pos2) -> (f32, Duration, Vec<Shape>) {
            self.time += wait;
            // egui draws again after every event, so only a real move sends one.
            let moved_to = (self.at != Some(at)).then_some(Event::PointerMoved(at));
            self.at = Some(at);
            let input = egui::RawInput {
                time: Some(self.time),
                events: moved_to.into_iter().collect(),
                ..Default::default()
            };
            let mut moved = 0.0;
            let mut output = self.ctx.run_ui(input, |ui| {
                let rect = Rect::from_min_size(pos2(10.0, 10.0), vec2(self.width, 20.0));
                let text = RichText::new(TEXT).color(Color32::WHITE);
                moved = draw(ui, rect, text, self.animated).1;
            });
            output.textures_delta.clear();
            let delay = output.viewport_output[&ViewportId::ROOT].repaint_delay;
            let shapes = output.shapes.into_iter().map(|shape| shape.shape);
            (moved, delay, shapes.collect())
        }
    }

    fn line() -> Line {
        Line {
            ctx: egui::Context::default(),
            time: 0.0,
            at: None,
            width: 100.0,
            animated: true,
        }
    }

    #[test]
    fn hidden_text_moves_evenly_to_its_end_and_back_when_the_pointer_leaves() {
        let mut line = line();
        let (inside, outside) = (pos2(20.0, 20.0), pos2(300.0, 200.0));
        for _ in 0..5 {
            line.frame(0.1, inside);
        }
        let mut steps = Vec::new();
        let mut last = line.frame(0.02, inside).0;
        loop {
            let (moved, delay, _) = line.frame(0.02, inside);
            if moved == last {
                assert_eq!(delay, Duration::MAX);
                break;
            }
            assert_eq!(delay, Duration::ZERO);
            steps.push(moved - last);
            last = moved;
        }
        assert!(steps.len() > 20, "{steps:?}");
        steps.pop();
        assert!(
            steps.iter().all(|step| (step - 2.0).abs() < 0.01),
            "{steps:?}"
        );
        assert_eq!(line.frame(5.0, inside).0, last);
        assert_eq!(line.frame(0.02, outside).0, 0.0);
        line.frame(0.02, outside);
        assert_eq!(line.frame(0.02, outside).1, Duration::MAX);
        // It waits again the next time.
        assert_eq!(line.frame(0.02, inside).0, 0.0);
        assert_eq!(line.frame(0.2, inside).0, 0.0);
    }

    #[test]
    fn text_stays_still_when_it_fits_or_without_animations() {
        let inside = pos2(20.0, 20.0);
        let ends = |shapes: &[Shape]| {
            let text = shapes.iter().find_map(|shape| match shape {
                Shape::Text(text) if text.galley.text() == TEXT => Some(text),
                _ => None,
            });
            let vertices = &text.unwrap().galley.rows[0].visuals.mesh.vertices;
            let shown = |vertex: &&egui::epaint::Vertex| vertex.pos.x > 80.0 && vertex.pos.x < 99.0;
            vertices.iter().filter(shown).map(|v| v.color.a()).min()
        };
        let mut wide = line();
        wide.width = 2000.0;
        let mut still = line();
        still.animated = false;
        for (line, faded) in [(&mut wide, false), (&mut still, true)] {
            for _ in 0..20 {
                assert_eq!(line.frame(0.1, inside).0, 0.0);
            }
            let (_, delay, shapes) = line.frame(0.1, inside);
            assert_eq!(delay, Duration::MAX);
            assert_eq!(ends(&shapes).unwrap() < 200, faded);
        }
    }
}
