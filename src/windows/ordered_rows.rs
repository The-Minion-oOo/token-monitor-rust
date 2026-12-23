use crate::desktop_locale::{fill, phrase};
use crate::desktop_look::{icons, rows};
use eframe::egui::{self, Response, Sense, Ui};

pub(super) fn grip(ui: &mut Ui, description: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(22.0, 28.0), Sense::click_and_drag());
    let visual = ui.style().interact(&response);
    if response.has_focus() {
        ui.painter()
            .rect_stroke(rect, 5, visual.fg_stroke, egui::StrokeKind::Inside);
    }
    for x in [-2.0, 2.0] {
        for y in [-4.0, 0.0, 4.0] {
            ui.painter().circle_filled(
                rect.center() + egui::vec2(x, y),
                1.0,
                visual.fg_stroke.color,
            );
        }
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), description)
    });
    response.on_hover_cursor(egui::CursorIcon::Grab)
}

pub(super) fn edit<const N: usize>(
    ui: &mut Ui,
    labels: [&'static str; N],
    mut hidden: Option<&mut [bool; N]>,
) -> Option<(usize, usize)> {
    let mut movement = None;
    for (index, label) in labels.into_iter().enumerate() {
        ui.push_id(label, |ui| {
            let mut buttons = |ui: &mut Ui| {
                for (icon, name, enabled, target) in [
                    (icons::CHEVRON_DOWN, "Down", index + 1 < N, index + 1),
                    (icons::CHEVRON_UP, "Up", index > 0, index.wrapping_sub(1)),
                ] {
                    let tooltip = if name == "Up" {
                        "Move {name} up"
                    } else {
                        "Move {name} down"
                    };
                    let tooltip = fill(ui, tooltip, &[("name", &phrase(ui, label))]);
                    let button = ui
                        .add_enabled_ui(enabled, |ui| rows::named_icon_button(ui, icon, name))
                        .inner
                        .on_hover_text(tooltip);
                    if button.clicked() {
                        movement = Some((index, target));
                    }
                }
            };
            let width = 80.0;
            if let Some(hidden) = &mut hidden {
                let mut shown = !hidden[index];
                rows::row(ui, label, None, width, |ui, _| {
                    rows::switch(ui, label, &mut shown);
                    buttons(ui);
                });
                hidden[index] = !shown;
            } else {
                rows::row(ui, label, None, width, |ui, _| buttons(ui));
            }
        });
    }
    movement
}
