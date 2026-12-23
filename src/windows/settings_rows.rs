//! Cards and rows shared by the Window settings tabs.

use super::appearance::Palette;
use eframe::egui::{self, Align, Layout, RichText, Sense, TextStyle, Ui, WidgetInfo, vec2};

pub(super) fn card(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    frame(ui, |ui| {
        if !title.is_empty() {
            let color = Palette::workspace(ui).secondary;
            ui.label(
                RichText::new(title.to_uppercase())
                    .small()
                    .monospace()
                    .color(color),
            );
        }
        add(ui);
    });
}

fn frame(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let line = ui.visuals().widgets.noninteractive.bg_stroke;
    egui::Frame::new()
        .corner_radius(8)
        .stroke(line)
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            add(ui);
        });
}

/// Shown when an unreadable settings file turned out to be readable after all.
pub(super) const RELOADED: &str = "Loaded the saved settings. Choose again.";

/// The title card of an optional surface. The introduction moves to the help
/// mark while the surface is on.
pub(super) fn hero(ui: &mut Ui, title: &str, intro: &str, summary: &str, enabled: &mut bool) {
    frame(ui, |ui| {
        ui.horizontal(|ui| {
            ui.strong(title);
            if *enabled {
                ui.small("ℹ").on_hover_text(intro);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                switch(ui, title, enabled);
            });
        });
        note(ui, if *enabled { summary } else { intro });
    });
}

/// Dims the cards of a surface that is off. Its settings stay editable.
pub(super) fn surface(ui: &mut Ui, enabled: bool, add: impl FnOnce(&mut Ui)) {
    ui.scope(|ui| {
        if !enabled {
            ui.multiply_opacity(0.55);
        }
        add(ui);
    });
}

pub(super) fn note(ui: &mut Ui, text: &str) {
    let color = Palette::workspace(ui).secondary;
    ui.label(RichText::new(text).small().color(color));
}

fn switch(ui: &mut Ui, name: &str, on: &mut bool) -> bool {
    let (rect, mut response) = ui.allocate_exact_size(vec2(32.0, 18.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *on, name));
    let palette = Palette::workspace(ui);
    let visuals = ui.style().interact(&response);
    let fill = if *on {
        palette.accent
    } else {
        visuals.weak_bg_fill
    };
    let border = if response.has_focus() {
        egui::Stroke::new(1.5, palette.accent)
    } else {
        visuals.bg_stroke
    };
    let painter = ui.painter();
    painter.rect(rect, 9, fill, border, egui::StrokeKind::Inside);
    let x = if *on {
        rect.right() - 9.0
    } else {
        rect.left() + 9.0
    };
    let knob = if *on {
        palette.panel
    } else {
        palette.secondary
    };
    painter.circle_filled(egui::pos2(x, rect.center().y), 6.0, knob);
    response.changed()
}

pub(super) fn switch_row(ui: &mut Ui, label: &str, on: &mut bool) -> bool {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            switch(ui, label, on)
        })
        .inner
    })
    .inner
}

/// One option from a short list. The options move below the label when they
/// don't fit beside it. Returns whether one was chosen, even the current one.
pub(super) fn choices<T: Copy + PartialEq>(
    ui: &mut Ui,
    label: &str,
    value: &mut T,
    options: &[(T, &str)],
) -> bool {
    let font = TextStyle::Button.resolve(ui.style());
    let spacing = ui.spacing().item_spacing.x;
    let padding = 2.0 * ui.spacing().button_padding.x + spacing;
    let width: f32 = ui.fonts_mut(|fonts| {
        options
            .iter()
            .map(|(_, name)| {
                let text = (*name).to_owned();
                let galley = fonts.layout_no_wrap(text, font.clone(), egui::Color32::WHITE);
                galley.size().x + padding
            })
            .sum()
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        let space = ui.available_size_before_wrap().x - width;
        if space > 0.0 {
            ui.add_space(space);
        } else {
            ui.end_row();
        }
        let mut chosen = false;
        for (option, name) in options {
            chosen |= ui.selectable_value(value, *option, *name).clicked();
        }
        chosen
    })
    .inner
}

/// A menu for longer lists. The options are only read while it is open.
pub(super) fn menu<T: AsRef<str>>(
    ui: &mut Ui,
    label: &str,
    selected: &str,
    options: impl Iterator<Item = T>,
) -> Option<usize> {
    let mut chosen = None;
    ui.horizontal(|ui| {
        let title = ui.label(label);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            egui::ComboBox::from_id_salt(label)
                .selected_text(selected)
                .show_ui(ui, |ui| {
                    for (index, name) in options.enumerate() {
                        let name = name.as_ref();
                        if ui.selectable_label(name == selected, name).clicked() {
                            chosen = Some(index);
                        }
                    }
                })
                .response
                .labelled_by(title.id);
        });
    });
    chosen
}

/// The labels drawn by a settings panel and whether each one is enabled.
#[cfg(test)]
pub(super) fn drawn(mut panel: impl FnMut(&mut Ui)) -> std::collections::BTreeMap<String, bool> {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            vec2(700.0, 900.0),
        )),
        focused: true,
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| panel(ui));
    output.textures_delta.clear();
    let tree = output.platform_output.accesskit_update.unwrap();
    tree.nodes
        .iter()
        .filter_map(|(_, node)| {
            let label = node.label().or(node.value())?;
            Some((label.to_owned(), !node.is_disabled()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::{Action, ActionRequest, TreeId};

    #[test]
    fn switches_report_their_state_and_options_wrap_in_a_narrow_window() {
        for width in [700.0, 212.0] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut on = false;
            let mut value = 0;
            let mut frame = |events| {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        events,
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(width, 400.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        card(ui, "Placement", |ui| {
                            switch_row(ui, "Fixture switch", &mut on);
                            let options = [(0, "Auto-hide"), (1, "Always visible")];
                            choices(ui, "Visibility", &mut value, &options);
                        });
                    },
                );
                output.textures_delta.clear();
                output.platform_output.accesskit_update.unwrap()
            };
            let tree = frame(Vec::new());
            let node = |name| {
                tree.nodes
                    .iter()
                    .find(|(_, node)| node.label() == Some(name))
                    .unwrap()
            };
            for name in ["Fixture switch", "Auto-hide", "Always visible"] {
                let bounds = node(name).1.bounds().unwrap();
                assert!(bounds.x1 <= f64::from(width), "{name} at {width}");
            }
            let target = node("Fixture switch").0;
            frame(vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node: target,
                data: None,
            })]);
            assert!(on);
        }
    }
}
