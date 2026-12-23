use crate::desktop_locale::{fill, phrase};
use crate::desktop_look::{icons, rows};
use eframe::egui::{self, Key, Modifiers, Response, Sense, Ui};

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

/// Where the arrow, Home and End keys move the row whose control has the focus.
pub(super) fn keys(ui: &Ui, control: &Response, index: usize, last: usize) -> Option<usize> {
    if !control.has_focus() {
        return None;
    }
    ui.memory_mut(|memory| {
        let filter = egui::EventFilter {
            vertical_arrows: true,
            ..Default::default()
        };
        memory.set_focus_lock_filter(control.id, filter);
    });
    let target = ui.input_mut(|input| {
        [
            (Key::ArrowUp, index.saturating_sub(1)),
            (Key::ArrowDown, (index + 1).min(last)),
            (Key::Home, 0),
            (Key::End, last),
        ]
        .into_iter()
        .find_map(|(key, target)| input.consume_key(Modifiers::NONE, key).then_some(target))
    })?;
    ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
    Some(target)
}

/// Draws where a dragged row would land beside this one, and returns the row and its new
/// place once it is dropped.
pub(super) fn drop<T: Copy + PartialEq + Send + Sync + 'static>(
    ui: &Ui,
    row: &Response,
    item: T,
    index: usize,
    shown: &[T],
) -> Option<(T, usize)> {
    let dragged = *row
        .dnd_hover_payload::<T>()
        .filter(|dragged| **dragged != item)?;
    let source = shown.iter().position(|&other| other == dragged)?;
    let pointer = ui.input(|input| input.pointer.interact_pos())?;
    let after = pointer.y >= row.rect.center().y;
    let edge = if after {
        row.rect.bottom()
    } else {
        row.rect.top()
    };
    ui.painter()
        .hline(row.rect.x_range(), edge, ui.visuals().selection.stroke);
    let boundary = index + usize::from(after);
    row.dnd_release_payload::<T>()
        .map(|_| (dragged, boundary - usize::from(source < boundary)))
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

/// A list to reorder by dragging or with the arrow keys. Clicking a name shows
/// its options below it.
pub(super) fn compose<T>(
    ui: &mut Ui,
    salt: &str,
    items: &mut Vec<T>,
    name: impl Fn(&T) -> &'static str,
    mut options: impl FnMut(&mut Ui, &mut T),
) {
    let id = ui.make_persistent_id(salt);
    let mut open: Option<usize> = ui.data(|data| data.get_temp(id)).flatten();
    let mut moved = None;
    let mut dropped = None;
    let mut removed = None;
    let mut centers = Vec::new();
    let mut handles = Vec::new();
    let filter = egui::EventFilter {
        vertical_arrows: true,
        ..Default::default()
    };
    for index in 0..items.len() {
        ui.push_id(index, |ui| {
            let label = name(&items[index]);
            let row = ui.horizontal(|ui| {
                let handle = grip(ui, &format!("Reorder {label}"));
                handles.push(handle.id);
                if handle.clicked() {
                    handle.request_focus();
                }
                if handle.has_focus() {
                    ui.memory_mut(|memory| memory.set_focus_lock_filter(handle.id, filter));
                    let pressed =
                        |key| ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key));
                    if pressed(egui::Key::ArrowUp) && index > 0 {
                        moved = Some((index, index - 1));
                    } else if pressed(egui::Key::ArrowDown) && index + 1 < items.len() {
                        moved = Some((index, index + 1));
                    }
                }
                if handle.drag_stopped() {
                    let at = ui.input(|input| input.pointer.latest_pos());
                    dropped = at.map(|at| (index, at.y));
                }
                if ui.selectable_label(open == Some(index), label).clicked() {
                    open = (open != Some(index)).then_some(index);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let remove = ui.small_button("✕").on_hover_text("Remove");
                    remove.widget_info(|| {
                        let text = format!("Remove {label}");
                        egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), text)
                    });
                    if remove.clicked() {
                        removed = Some(index);
                    }
                });
            });
            centers.push(row.response.rect.center().y);
            if open == Some(index) {
                ui.indent("options", |ui| options(ui, &mut items[index]));
            }
        });
    }
    if let Some((from, y)) = dropped {
        let above = |(index, center): (usize, &f32)| index != from && *center < y;
        moved = Some((
            from,
            centers.iter().enumerate().filter(|row| above(*row)).count(),
        ));
    }
    if let Some((from, to)) = moved.filter(|(from, to)| from != to) {
        let item = items.remove(from);
        items.insert(to, item);
        open = None;
        if dropped.is_none() {
            ui.memory_mut(|memory| memory.request_focus(handles[to]));
        }
    }
    if let Some(index) = removed {
        items.remove(index);
        open = None;
    }
    ui.data_mut(|data| data.insert_temp(id, open));
}
