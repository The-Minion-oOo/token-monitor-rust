use eframe::egui::{self, Ui};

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
