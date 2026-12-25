//! The history of a window, shown while the pointer is over its meter.

use super::{ends, font, line};
use crate::desktop_locale::phrase;
use crate::desktop_look::Look;
use crate::windows::limit_history::{Chart, DAYS};
use eframe::egui::{Color32, Rect, RichText, Shape, Stroke, Ui, pos2, vec2};

const WIDTH: f32 = 230.0;

pub(super) fn show(ui: &mut Ui, chart: &Chart, color: Color32) {
    let look = Look::of(ui);
    let small = font(ui, 10.0);
    ui.set_width(WIDTH);
    if chart.is_empty() {
        let note = phrase(ui, "History starts with successful readings.");
        ui.label(RichText::new(note).font(small).color(look.muted));
        return;
    }
    let caption = |ui: &mut Ui, left: &str, right: &str| {
        let rect = line(ui, 14.0);
        let texts = [(left, &small, look.muted), (right, &small, look.text)];
        ends(ui, rect, 0.0, texts);
    };
    let plot = |ui: &mut Ui, height: f32| -> Rect {
        let rect = line(ui, height).shrink2(vec2(1.0, 2.0));
        let base = Stroke::new(1.0, look.line(0.16));
        ui.painter().hline(rect.x_range(), rect.bottom(), base);
        rect
    };
    caption(ui, phrase(ui, "Remaining over time"), "");
    let rect = plot(ui, 52.0);
    let at = |[x, y]: [f32; 2]| {
        pos2(
            rect.left() + x * rect.width(),
            rect.bottom() - y * rect.height(),
        )
    };
    if chart.cycle {
        let guide = Stroke::new(1.0, look.tint(color, 0.35));
        let even = [at([0.0, 1.0]), at([1.0, 0.0])];
        ui.painter()
            .extend(Shape::dashed_line(&even, guide, 3.0, 3.0));
    }
    for points in &chart.lines {
        let points: Vec<_> = points.iter().copied().map(at).collect();
        match points[..] {
            [point] => _ = ui.painter().circle_filled(point, 1.5, color),
            _ => _ = ui.painter().line(points, Stroke::new(1.5, color)),
        }
    }
    let today = chart.today();
    let today = today.as_deref();
    let today = today.unwrap_or_else(|| phrase(ui, "Insufficient data"));
    let today = format!("{} · {today}", phrase(ui, "Today"));
    caption(ui, phrase(ui, "Daily quota usage"), &today);
    let rect = plot(ui, 36.0);
    let step = rect.width() / DAYS as f32;
    for (index, bar) in chart.bars().into_iter().enumerate() {
        let Some(bar) = bar else { continue };
        let left = rect.left() + step * index as f32 + 2.0;
        let top = rect.bottom() - (bar * rect.height()).max(1.5);
        let bar = Rect::from_min_max(pos2(left, top), pos2(left + step - 4.0, rect.bottom()));
        ui.painter().rect_filled(bar, 1, look.tint(color, 0.7));
    }
}
