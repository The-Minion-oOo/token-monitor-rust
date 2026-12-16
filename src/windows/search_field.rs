use eframe::egui::{self, Id, Key, Modifiers, Response, TextEdit, Ui};

#[derive(Default)]
pub(super) struct SearchField {
    pub(super) query: String,
    pub(super) open: bool,
    pub(super) focus: bool,
}

impl SearchField {
    pub(super) fn button(&mut self, ui: &mut Ui, label: &str) -> (Id, bool) {
        self.open |= self.focus;
        let button = ui.selectable_label(self.open, label);
        self.toggle(&button)
    }

    pub(super) fn icon_button(&mut self, ui: &mut Ui, label: &str, height: f32) -> (Id, bool) {
        self.open |= self.focus;
        let button = ui.add_sized(
            [28.0, height],
            egui::Button::new("").frame_when_inactive(false),
        );
        let center = button.rect.center() - egui::vec2(1.0, 1.0);
        let color = if self.open {
            ui.visuals().selection.stroke.color
        } else {
            ui.style().interact(&button).fg_stroke.color
        };
        let stroke = egui::Stroke::new(1.25, color);
        ui.painter().circle_stroke(center, 3.5, stroke);
        ui.painter().line_segment(
            [center + egui::vec2(2.5, 2.5), center + egui::vec2(5.0, 5.0)],
            stroke,
        );
        let toggled = self.toggle(&button);
        button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
        button.on_hover_text(label);
        toggled
    }

    fn toggle(&mut self, button: &Response) -> (Id, bool) {
        let mut changed = false;
        if button.clicked() {
            self.open = !self.open;
            self.focus = self.open;
            changed = !self.open && !self.query.is_empty();
            if changed {
                self.query.clear();
            }
        }
        (button.id, changed)
    }

    pub(super) fn input(&mut self, ui: &mut Ui, button: Id, hint: &str, salt: &str) -> bool {
        if !self.open {
            return false;
        }
        ui.horizontal(|ui| {
            let has_query = !self.query.is_empty();
            let width = ui.available_width() - if has_query { 56.0 } else { 0.0 };
            let id = ui.make_persistent_id(salt);
            let escape = ui
                .memory(|memory| memory.has_focus(id) || memory.had_focus_last_frame(id))
                && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
            let input = ui
                .add(
                    TextEdit::singleline(&mut self.query)
                        .id(id)
                        .hint_text(hint)
                        .desired_width(width.max(80.0))
                        .char_limit(256),
                )
                .labelled_by(button);
            if std::mem::take(&mut self.focus) {
                input.request_focus();
            }
            let clear = has_query && ui.button("Clear").clicked();
            if escape && !has_query {
                self.open = false;
                ui.memory_mut(|memory| memory.request_focus(button));
                ui.ctx().request_repaint();
            } else if clear || escape {
                self.query.clear();
                input.request_focus();
            }
            input.changed() || clear || escape
        })
        .inner
    }
}
