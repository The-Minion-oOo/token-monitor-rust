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
            ui.horizontal(|ui| {
                if let Some(hidden) = &mut hidden {
                    let mut shown = !hidden[index];
                    ui.checkbox(&mut shown, label);
                    hidden[index] = !shown;
                } else {
                    ui.label(label);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(index + 1 < N, egui::Button::new("Down"))
                        .on_hover_text(format!("Move {label} down"))
                        .clicked()
                    {
                        movement = Some((index, index + 1));
                    }
                    if ui
                        .add_enabled(index > 0, egui::Button::new("Up"))
                        .on_hover_text(format!("Move {label} up"))
                        .clicked()
                    {
                        movement = Some((index, index - 1));
                    }
                });
            });
        });
    }
    movement
}
