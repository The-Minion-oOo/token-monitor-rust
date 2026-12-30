//! Content that scrolls under an edge fades out itself. egui paints the background over it
//! instead, and that shows as a shadow where the window is glass.

use eframe::egui::epaint::{ClippedShape, shape_transform::adjust_colors};
use eframe::egui::layers::ShapeIdx;
use eframe::egui::{Color32, Rect, Ui, scroll_area::ScrollAreaOutput};

#[derive(Clone, Copy)]
pub(super) enum Side {
    Left,
    Top,
    Bottom,
}

/// Everything that is painted from here on.
pub(super) struct Fade(ShapeIdx);

impl Fade {
    pub(super) fn begin(ui: &Ui) -> Self {
        let layer = ui.layer_id();
        let next = ui.graphics(|all| all.get(layer).map(|list| list.next_idx()));
        Self(next.unwrap_or(ShapeIdx(0)))
    }

    /// Clears the content toward one side of `view`, over `size` points.
    pub(super) fn side(&self, ui: &Ui, view: Rect, side: Side, size: f32) {
        // The part between two distances from the side.
        let band = |from: f32, to: f32| match side {
            Side::Left => view
                .with_max_x(view.left() + to)
                .with_min_x(view.left() + from),
            Side::Top => view
                .with_max_y(view.top() + to)
                .with_min_y(view.top() + from),
            Side::Bottom => view
                .with_min_y(view.bottom() - to)
                .with_max_y(view.bottom() - from),
        };
        let faded = band(0.0, size);
        let layer = ui.layer_id();
        ui.graphics_mut(|all| {
            let list = all.entry(layer);
            let shapes = list.all_entries().enumerate().skip(self.0.0);
            let touched = shapes.filter(|(_, own)| {
                let seen = own.clip_rect.intersect(own.shape.visual_bounding_rect());
                seen.intersect(faded).is_positive()
            });
            let touched: Vec<(usize, ClippedShape)> =
                touched.map(|(at, own)| (at, own.clone())).collect();
            for (at, own) in touched {
                list.mutate_shape(ShapeIdx(at), |own| {
                    let clip = &mut own.clip_rect;
                    match side {
                        Side::Left => clip.min.x = clip.min.x.max(faded.right()),
                        Side::Top => clip.min.y = clip.min.y.max(faded.bottom()),
                        Side::Bottom => clip.max.y = clip.max.y.min(faded.top()),
                    }
                });
                for step in 0..size.ceil() as usize {
                    let from = step as f32;
                    let clip = band(from, (from + 1.0).min(size)).intersect(own.clip_rect);
                    if !clip.is_positive() {
                        continue;
                    }
                    let left = (from + 0.5) / size;
                    let mut shape = own.shape.clone();
                    adjust_colors(&mut shape, move |color| {
                        if *color != Color32::PLACEHOLDER {
                            *color = color.gamma_multiply(left.min(1.0));
                        }
                    });
                    list.add(clip, shape);
                }
            }
        });
    }

    /// Both ends of a list in the Dashboard, where it goes on.
    pub(super) fn ends<R>(&self, ui: &Ui, list: &ScrollAreaOutput<R>) {
        let (view, above) = (list.inner_rect, list.state.clamped_offset().y);
        if above > 3.0 {
            self.side(ui, view, Side::Top, 18.0);
        }
        if above + view.height() < list.content_size.y - 3.0 {
            self.side(ui, view, Side::Bottom, 18.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{self, pos2, vec2};

    #[test]
    fn the_content_fades_and_nothing_covers_the_background() {
        let ctx = egui::Context::default();
        let view = Rect::from_min_size(pos2(10.0, 10.0), vec2(100.0, 50.0));
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let fade = Fade::begin(ui);
            for left in [5.0, 60.0] {
                let tile = Rect::from_min_size(pos2(left, 20.0), vec2(20.0, 9.0));
                ui.painter()
                    .with_clip_rect(view)
                    .rect_filled(tile, 0.0, Color32::WHITE);
            }
            fade.side(ui, view, Side::Left, 9.0);
        });
        output.textures_delta.clear();
        let tiles = output.shapes.iter().filter_map(|own| match &own.shape {
            egui::Shape::Rect(tile) if tile.rect.height() == 9.0 => Some((own.clip_rect, tile)),
            _ => None,
        });
        let tiles: Vec<_> = tiles.collect();
        // One tile keeps the part beyond the fade and gets a strip for each point of it.
        assert_eq!(tiles.len(), 2 + 9);
        assert_eq!((tiles[0].0.left(), tiles[1].0.left()), (19.0, 10.0));
        let strips: Vec<_> = tiles[2..].iter().map(|(_, tile)| tile.fill.a()).collect();
        assert!(strips.is_sorted() && strips[0] < 20 && strips[8] > 235);
        assert!(tiles.iter().all(|(clip, _)| clip.left() >= view.left()));
    }
}
