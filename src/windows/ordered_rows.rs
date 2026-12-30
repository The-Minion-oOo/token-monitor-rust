use super::appearance::Palette;
use crate::desktop_locale::phrase;
use crate::desktop_look::{Look, bold, outlined, rows};
use eframe::egui::{
    self, Align, Color32, Id, Key, Layout, Modifiers, Rect, Response, RichText, Sense, Stroke, Ui,
    Vec2, vec2,
};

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

/// A [`grip`] at `place` that shows only while the pointer is on its row or it has the focus.
pub(super) fn quiet_grip(ui: &mut Ui, row: Rect, place: Rect, description: &str) -> Response {
    let id = ui.scope_id().with("grip");
    let focused = ui.data(|data| data.get_temp(id)).unwrap_or(false);
    let shown = focused || ui.rect_contains_pointer(row);
    let place = egui::UiBuilder::new().scope_id(id).max_rect(place);
    let handle = ui
        .scope_builder(place, |ui| {
            if !shown {
                ui.set_opacity(0.0);
            }
            grip(ui, description)
        })
        .inner;
    if handle.clicked() {
        handle.request_focus();
    }
    let focus = handle.has_focus();
    if focus != focused {
        ui.data_mut(|data| data.insert_temp(id, focus));
        ui.ctx().request_repaint();
    }
    handle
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

/// How an item looks in a composer.
pub(super) enum Mark {
    Text(&'static str),
    Picture(egui::TextureId, Vec2),
}

#[derive(Clone, Copy, PartialEq)]
enum Open {
    Item(usize),
    Add,
}

/// The dark strip under a readout's picture.
pub(super) fn strip(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let look = Look::of(ui);
    egui::Frame::new()
        .fill(look.tint(look.sunken, 0.72))
        .stroke(Stroke::new(1.0, look.line(0.14)))
        .corner_radius(9)
        .inner_margin(egui::Margin::symmetric(5, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

/// A small copy of a surface. Its items are dragged or moved with the arrow keys, and the
/// pane shows the options of the chosen one.
pub(super) struct Composer<'a> {
    pub(super) salt: &'a str,
    pub(super) title: &'a str,
    pub(super) hint: &'a str,
    pub(super) empty: &'a str,
    pub(super) add: &'a str,
    pub(super) reset: bool,
    /// A column beside its pane instead of a line above it.
    pub(super) down: bool,
    pub(super) limit: usize,
    pub(super) marks: Vec<Mark>,
}

/// A button beside the name of the chosen item.
enum Press {
    Remove,
    Duplicate,
}

impl Composer<'_> {
    /// `add` lists what can be added and returns the choice. Returns whether Reset was pressed.
    pub(super) fn show<T>(
        &self,
        ui: &mut Ui,
        items: &mut Vec<T>,
        name: impl Fn(&T) -> &'static str,
        options: impl FnOnce(&mut Ui, &mut T),
        add: impl FnOnce(&mut Ui) -> Option<T>,
    ) -> bool {
        self.show_with(ui, items, name, None, options, add)
    }

    /// `copy` makes the second of two equal items, where a list can have them.
    pub(super) fn show_with<T>(
        &self,
        ui: &mut Ui,
        items: &mut Vec<T>,
        name: impl Fn(&T) -> &'static str,
        copy: Option<fn(&T) -> T>,
        options: impl FnOnce(&mut Ui, &mut T),
        add: impl FnOnce(&mut Ui) -> Option<T>,
    ) -> bool {
        let id = ui.make_persistent_id(self.salt);
        let open: Option<Open> = ui.data(|data| data.get_temp(id)).flatten();
        let mut open = open.filter(|open| match open {
            Open::Item(index) => *index < items.len(),
            Open::Add => items.len() < self.limit,
        });
        if self.down && open.is_none() && !items.is_empty() {
            open = Some(Open::Item(0));
        }
        let reset = self.heading(ui);
        let names: Vec<_> = items.iter().map(&name).collect();
        let pane = |ui: &mut Ui, open: &mut Option<Open>| match *open {
            Some(Open::Add) => {
                if let Some(item) = rows::frame(ui, add) {
                    items.push(item);
                    *open = Some(Open::Item(items.len() - 1));
                }
            }
            Some(Open::Item(index)) => rows::frame(ui, |ui| {
                let copy = copy.filter(|_| items.len() < self.limit);
                match self.head(ui, index, names[index], copy.is_some()) {
                    Some(Press::Remove) => {
                        items.remove(index);
                        *open = None;
                    }
                    Some(Press::Duplicate) => {
                        items.extend(copy.map(|copy| copy(&items[index])));
                        *open = Some(Open::Item(items.len() - 1));
                    }
                    None => {
                        ui.push_id(index, |ui| options(ui, &mut items[index]));
                    }
                }
            }),
            None if self.down => rows::frame(ui, |ui| rows::note(ui, self.empty)),
            None => (),
        };
        let shown = open;
        let mut moved = None;
        if self.down {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                moved = self.rail(ui, id, &names, &mut open);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    // The rail can change the choice after this frame's options were laid out.
                    pane(ui, &mut open);
                });
            });
        } else {
            strip(ui, |ui| {
                let layout = Layout::right_to_left(Align::Center);
                ui.allocate_ui_with_layout(vec2(ui.available_width(), 28.0), layout, |ui| {
                    self.add_button(ui, names.len(), &mut open);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        if names.is_empty() {
                            rows::note(ui, self.empty);
                        }
                        let bar = egui::containers::scroll_area::ScrollBarVisibility::AlwaysHidden;
                        egui::ScrollArea::horizontal()
                            .id_salt(self.salt)
                            .scroll_bar_visibility(bar)
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.x = 0.5;
                                moved = self.items(ui, id, &names, &mut open);
                            });
                    });
                });
            });
            ui.add_space(4.0);
            pane(ui, &mut open);
        }
        if let Some((from, to)) = moved {
            let item = items.remove(from);
            items.insert(to, item);
            open = Some(Open::Item(to));
        }
        if open != shown {
            ui.ctx().request_repaint();
        }
        ui.data_mut(|data| data.insert_temp(id, open));
        reset
    }

    fn heading(&self, ui: &mut Ui) -> bool {
        let look = Look::of(ui);
        let hint = RichText::new(phrase(ui, self.hint)).small();
        let hint = egui::WidgetText::from(hint.color(look.muted));
        let wrap = Some(egui::TextWrapMode::Extend);
        let hint = hint.into_galley(ui, wrap, f32::INFINITY, egui::TextStyle::Small);
        let (pressed, fits) = ui
            .horizontal(|ui| {
                ui.label(phrase(ui, self.title));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let pressed = self.reset && small_button(ui, "Reset", look.accent);
                    let fits = hint.size().x <= ui.available_width();
                    if fits {
                        ui.label(hint);
                    }
                    (pressed, fits)
                })
                .inner
            })
            .inner;
        if !fits {
            rows::note(ui, self.hint);
        }
        pressed
    }

    /// The name of the chosen item and its buttons.
    fn head(&self, ui: &mut Ui, index: usize, name: &str, copies: bool) -> Option<Press> {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let color = Palette::active(ui.ctx()).error;
                let mut pressed = small_button(ui, "Remove", color).then_some(Press::Remove);
                let accent = Look::of(ui).accent;
                if copies && small_button(ui, "Duplicate", accent) {
                    pressed = Some(Press::Duplicate);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if self.down
                        && let Some(Mark::Picture(texture, _)) = self.marks.get(index)
                    {
                        ui.image((*texture, vec2(14.0, 14.0)));
                    }
                    let name = bold(ui, phrase(ui, name));
                    ui.add(egui::Label::new(name).truncate());
                });
                pressed
            })
            .inner
        })
        .inner
    }

    fn rail(
        &self,
        ui: &mut Ui,
        id: Id,
        names: &[&str],
        open: &mut Option<Open>,
    ) -> Option<(usize, usize)> {
        let look = Look::of(ui);
        egui::Frame::new()
            .fill(look.tint(look.sunken, 0.42))
            .stroke(Stroke::new(1.0, look.line(0.14)))
            .corner_radius(25)
            .inner_margin(egui::Margin::symmetric(5, 9))
            .show(ui, |ui| {
                ui.set_width(38.0);
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.vertical_centered(|ui| {
                    let moved = self.items(ui, id, names, open);
                    self.add_button(ui, names.len(), open);
                    moved
                })
                .inner
            })
            .inner
    }

    fn size(&self, mark: Option<&Mark>, ui: &Ui, name: &str) -> Vec2 {
        match mark {
            Some(Mark::Picture(..)) if self.down => vec2(34.0, 34.0),
            _ if self.down => vec2(38.0, 26.0),
            Some(Mark::Picture(_, size)) => vec2(size.x.max(8.0), 22.0),
            _ => vec2(rows::text_width(ui, phrase(ui, name)) + 8.0, 22.0),
        }
    }

    /// Returns where a drop or an arrow key moves an item.
    fn items(
        &self,
        ui: &mut Ui,
        id: Id,
        names: &[&str],
        open: &mut Option<Open>,
    ) -> Option<(usize, usize)> {
        let axis = usize::from(self.down);
        let mut moved = None;
        let mut drag = None;
        let target = id.with("target");
        let mut shown = Vec::with_capacity(names.len());
        for (index, name) in names.iter().enumerate() {
            let size = self.size(self.marks.get(index), ui, name);
            let (_, rect) = ui.allocate_space(size);
            let response = ui.interact(rect, id.with(index), Sense::click_and_drag());
            let chosen = *open == Some(Open::Item(index));
            let name = phrase(ui, name);
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), chosen, name)
            });
            if response.clicked() {
                response.request_focus();
                // Another click closes the options under a strip.
                *open = (self.down || !chosen).then_some(Open::Item(index));
            }
            if response.has_focus() {
                moved = self.arrow(ui, response.id, index, names.len()).or(moved);
            }
            if response.dragged() {
                drag = response.total_drag_delta().map(|by| (index, by[axis]));
            }
            // The release no longer says how far the pointer moved.
            if response.drag_stopped() {
                moved = ui.data(|data| data.get_temp(target));
            }
            shown.push((rect, response, chosen));
        }
        let drag = drag.map(|(from, by)| {
            let center = shown[from].0.center()[axis] + by;
            let above = |(index, (rect, ..)): &(usize, &(Rect, Response, bool))| {
                *index != from && rect.center()[axis] < center
            };
            let to = shown.iter().enumerate().filter(above).count();
            ui.data_mut(|data| data.insert_temp(target, (from, to)));
            (from, to, by)
        });
        let gap = ui.spacing().item_spacing[axis];
        for (index, (rect, response, chosen)) in shown.iter().enumerate() {
            let shift = match drag {
                Some((from, _, by)) if from == index => by,
                Some((from, to, _)) => {
                    let space = shown[from].0.size()[axis] + gap;
                    let after = if (from + 1..=to).contains(&index) {
                        -space
                    } else {
                        0.0
                    };
                    if (to..from).contains(&index) {
                        space
                    } else {
                        after
                    }
                }
                None => 0.0,
            };
            let mut by = Vec2::ZERO;
            by[axis] = shift;
            self.paint(
                ui,
                rect.translate(by),
                response,
                *chosen,
                index,
                names[index],
            );
        }
        let moved = moved.filter(|(from, to)| from != to);
        if let Some((_, to)) = moved {
            ui.memory_mut(|memory| memory.request_focus(id.with(to)));
        }
        moved
    }

    fn arrow(&self, ui: &Ui, id: Id, index: usize, count: usize) -> Option<(usize, usize)> {
        let filter = egui::EventFilter {
            vertical_arrows: self.down,
            horizontal_arrows: !self.down,
            ..Default::default()
        };
        ui.memory_mut(|memory| memory.set_focus_lock_filter(id, filter));
        let [back, on] = if self.down {
            [egui::Key::ArrowUp, egui::Key::ArrowDown]
        } else {
            [egui::Key::ArrowLeft, egui::Key::ArrowRight]
        };
        let pressed = |key| ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key));
        if pressed(back) {
            index.checked_sub(1).map(|to| (index, to))
        } else {
            (pressed(on) && index + 1 < count).then_some((index, index + 1))
        }
    }

    fn paint(
        &self,
        ui: &Ui,
        rect: Rect,
        response: &Response,
        chosen: bool,
        index: usize,
        name: &str,
    ) {
        let look = Look::of(ui);
        let painter = ui.painter();
        let mark = self.marks.get(index);
        let picture = matches!(mark, Some(Mark::Picture(..)));
        let lit = response.hovered() || outlined(response);
        let (radius, fill, line) = if self.down {
            let radius = if picture { 17 } else { 9 };
            let line = if chosen || outlined(response) {
                Stroke::new(2.0, look.tint(look.accent, 0.9))
            } else {
                Stroke::new(1.5, look.overlay(0.16))
            };
            (radius, look.overlay(if lit { 0.08 } else { 0.04 }), line)
        } else if chosen {
            let line = Stroke::new(1.0, look.tint(look.accent, 0.5));
            (6, look.tint(look.accent, 0.1), line)
        } else if lit {
            (6, look.overlay(0.055), Stroke::new(1.0, look.line(0.14)))
        } else {
            (6, Color32::TRANSPARENT, Stroke::NONE)
        };
        crate::desktop_look::bordered(painter, rect, radius, fill, line);
        match mark {
            Some(Mark::Picture(texture, size)) => {
                let rect = Rect::from_center_size(rect.center(), *size);
                let whole = Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
                painter.image(*texture, rect, whole, Color32::WHITE);
            }
            mark => {
                let (text, size) = match mark {
                    Some(Mark::Text(text)) => (*text, 9.0),
                    _ => (name, egui::TextStyle::Body.resolve(ui.style()).size),
                };
                let galley = |size: f32| {
                    let text = bold(ui, phrase(ui, text)).size(size).color(look.text);
                    let extend = Some(egui::TextWrapMode::Extend);
                    egui::WidgetText::from(text).into_galley(
                        ui,
                        extend,
                        f32::INFINITY,
                        egui::TextStyle::Body,
                    )
                };
                let mut text = galley(size);
                let room = rect.width() - 5.0;
                if text.size().x > room {
                    text = galley(size * room / text.size().x);
                }
                let at = rect.center() - text.size() / 2.0;
                painter.galley(at, text, look.text);
            }
        }
    }

    fn add_button(&self, ui: &mut Ui, count: usize, open: &mut Option<Open>) {
        let label = phrase(ui, self.add);
        let shown = *open == Some(Open::Add);
        ui.add_enabled_ui(count < self.limit, |ui| {
            let (rect, response) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), shown, label)
            });
            let look = Look::of(ui);
            let lit = shown || response.hovered() || outlined(&response);
            let (line, fill, color) = if lit {
                let accent = |strength| look.tint(look.accent, strength);
                (accent(0.7), accent(0.12), look.accent)
            } else if self.down {
                (look.line(0.24), Color32::TRANSPARENT, look.muted)
            } else {
                (look.line(0.14), look.overlay(0.045), look.text)
            };
            let line = Stroke::new(1.0, line);
            let painter = ui.painter();
            if self.down {
                painter.circle_filled(rect.center(), 13.0, fill);
                rows::dashed_ring(painter, rect.center(), 12.5, line);
            } else {
                crate::desktop_look::bordered(painter, rect, 7, fill, line);
            }
            for arm in [vec2(4.0, 0.0), vec2(0.0, 4.0)] {
                let center = rect.center();
                painter.line_segment([center - arm, center + arm], Stroke::new(1.2, color));
            }
            if response.on_hover_text(label).clicked() {
                *open = (!shown).then_some(Open::Add);
            }
        });
    }
}

fn small_button(ui: &mut Ui, text: &str, color: Color32) -> bool {
    let text = RichText::new(phrase(ui, text)).small().color(color);
    ui.spacing_mut().button_padding.x = 6.0;
    ui.add(egui::Button::new(text).frame_when_inactive(false))
        .clicked()
}

/// What a composer can add, in named groups. Returns the choice.
pub(super) fn additions<T: Copy>(
    ui: &mut Ui,
    columns: usize,
    groups: &[(&str, Vec<(T, &str)>)],
) -> Option<T> {
    let mut chosen = None;
    for (group, choices) in groups.iter().filter(|(_, choices)| !choices.is_empty()) {
        rows::note(ui, group);
        ui.columns(columns, |columns| {
            for (index, (item, name)) in choices.iter().enumerate() {
                let ui = &mut columns[index % columns.len()];
                let name = phrase(ui, name);
                let button = egui::Button::selectable(false, name).wrap();
                if ui.add(button).clicked() {
                    chosen = Some(*item);
                }
            }
        });
    }
    chosen
}

/// Presses the button at `from`, moves to `to` and lets go, with a frame for each step.
#[cfg(test)]
pub(super) fn dragged(from: egui::Pos2, to: egui::Pos2, mut draw: impl FnMut(&mut Ui)) {
    let ctx = egui::Context::default();
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let moved = egui::Event::PointerMoved;
    let mut steps = vec![vec![], vec![moved(from)], vec![button(from, true)]];
    steps.extend((1..=4).map(|step| vec![moved(from.lerp(to, step as f32 / 4.0))]));
    steps.extend([vec![button(to, false)], vec![]]);
    for events in steps {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::splat(600.0))),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, &mut draw);
        output.textures_delta.clear();
    }
}
