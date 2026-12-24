use super::page_header::action_button;
use crate::desktop_look::icons;
use eframe::egui::{Id, Key, Modifiers, TextEdit, Ui};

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
                ui.ctx()
                    .accesskit_node_builder(button, |node| node.set_expanded(false));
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
