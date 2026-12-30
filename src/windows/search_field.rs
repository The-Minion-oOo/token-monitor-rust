use super::page_header::action_button;
use crate::desktop_locale::{Text, text};
use crate::desktop_look::{Look, icons};
use eframe::egui::{self, Id, Key, Modifiers, Rect, Sense, TextEdit, Ui, Vec2, vec2};

fn escape_in(ui: &Ui, field: Id) -> bool {
    ui.memory(|memory| memory.has_focus(field) || memory.had_focus_last_frame(field))
        && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape))
}

/// Clear a focused search. An already empty field lets Escape reach the containing view.
pub(super) fn clear_on_escape(ui: &Ui, field: Id, query: &mut String) -> bool {
    if query.is_empty() || !escape_in(ui, field) {
        return false;
    }
    query.clear();
    true
}

#[derive(Default)]
pub(super) struct SearchField {
    pub(super) query: String,
    pub(super) open: bool,
    pub(super) focus: bool,
    pub(super) button: Option<Id>,
}

impl SearchField {
    /// The button that shows and hides the field. Returns whether that cleared a search.
    pub(super) fn button(&mut self, ui: &mut Ui, label: &str) -> bool {
        self.open |= self.focus;
        let button = action_button(ui, icons::SEARCH, None, label, self.open);
        self.button = Some(button.id);
        let mut cleared = false;
        if button.clicked() {
            self.open = !self.open;
            self.focus = self.open;
            cleared = !self.open && !self.query.is_empty();
            if cleared {
                self.query.clear();
            }
        }
        ui.ctx()
            .accesskit_node_builder(button.id, |node| node.set_expanded(self.open));
        button.on_hover_text(label);
        cleared
    }

    pub(super) fn input(&mut self, ui: &mut Ui, hint: &str, salt: &str) -> bool {
        let Some(button) = self.button.filter(|_| self.open) else {
            return false;
        };
        let look = Look::of(ui);
        let id = ui.make_persistent_id(salt);
        let focused = ui.memory(|memory| memory.has_focus(id));
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
        // Closer to the button that opened it than to the list.
        let rect = rect.translate(vec2(0.0, -8.0));
        let border = match focused {
            true => look.tint(look.accent, 0.45),
            false => look.line(0.22),
        };
        let border = egui::Stroke::new(1.0, border);
        let fill = look.tint(look.sunken, 0.34);
        let painter = ui.painter();
        crate::desktop_look::bordered(painter, rect, 8, fill, border);
        if focused {
            let glow = egui::Stroke::new(2.0, look.tint(look.accent, 0.1));
            painter.rect_stroke(rect.shrink(1.0), 7, glow, egui::StrokeKind::Inside);
        }
        let mark = Rect::from_center_size(rect.left_center() + vec2(15.5, 0.0), Vec2::splat(12.0));
        icons::paint(painter, icons::SEARCH, mark, look.muted);
        let inside = rect.with_min_x(rect.left() + 27.0);
        let inside = inside.with_max_x(rect.right() - 4.0);
        let layout = egui::Layout::left_to_right(egui::Align::Center);
        let inside = egui::UiBuilder::new().max_rect(inside).layout(layout);
        let changed = ui.scope_builder(inside, |ui| {
            let has_query = !self.query.is_empty();
            ui.spacing_mut().item_spacing.x = 0.0;
            let width = ui.available_width() - if has_query { 22.0 } else { 0.0 };
            let escape = escape_in(ui, id);
            let input = ui
                .add(
                    TextEdit::singleline(&mut self.query)
                        .id(id)
                        .frame(egui::Frame::NONE)
                        .hint_text(hint)
                        .desired_width(width)
                        .min_size(vec2(0.0, 30.0))
                        .align(egui::Align2::LEFT_CENTER)
                        .char_limit(256),
                )
                .labelled_by(button);
            if std::mem::take(&mut self.focus) {
                input.request_focus();
            }
            let clear = has_query && clear_button(ui);
            if escape && !has_query {
                self.open = false;
                ui.ctx()
                    .accesskit_node_builder(button, |node| node.set_expanded(false));
                ui.memory_mut(|memory| memory.request_focus(button));
                ui.ctx().request_repaint();
            } else if clear || escape {
                self.query.clear();
                input.request_focus();
            }
            input.changed() || clear || escape
        });
        ui.add_space(8.0);
        changed.inner
    }
}

fn clear_button(ui: &mut Ui) -> bool {
    let look = Look::of(ui);
    let label = text(ui, Text::ClearSearch);
    let (rect, button) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    if button.hovered() {
        ui.painter().rect_filled(rect, 5, look.overlay(0.08));
    }
    if button.has_focus() {
        let ring = egui::Stroke::new(2.0, look.tint(look.accent, 0.32));
        ui.painter()
            .rect_stroke(rect, 5, ring, egui::StrokeKind::Inside);
    }
    let lit = button.hovered() || button.has_focus();
    let color = if lit { look.text } else { look.muted };
    for side in [-3.0, 3.0] {
        let line = [vec2(-side, -3.0), vec2(side, 3.0)].map(|end| rect.center() + end);
        ui.painter()
            .line_segment(line, egui::Stroke::new(1.0, color));
    }
    button.on_hover_text(label).clicked()
}
