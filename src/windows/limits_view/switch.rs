//! The button that signs Codex on this computer in to an account that was added here.

use super::{Account, font};
use crate::desktop_locale::{fill, phrase};
use crate::desktop_look::{Look, bordered, outlined};
use crate::windows::codex_limits::account_switch::Button;
use eframe::egui::{self, Align2, Rect, Sense, Ui, pos2, vec2};
use std::cell::Cell;

/// The accounts that Codex can be switched to, and the one that was clicked.
#[derive(Default)]
pub(in crate::windows) struct Switches {
    pub(super) buttons: Vec<(u64, Button)>,
    pub(super) clicked: Cell<Option<u64>>,
}

impl Switches {
    pub(super) fn new(buttons: Vec<(u64, Button)>) -> Self {
        Self {
            buttons,
            ..Self::default()
        }
    }

    /// Shows the button behind the title of an account while the pointer is over them or one
    /// has the focus, and for as long as there is something to say.
    pub(super) fn ui(&self, ui: &Ui, account: &Account, title: Rect) {
        let own = |own: &&(u64, Button)| Some(own.0) == account.slot;
        let Some(&(slot, state)) = self.buttons.iter().find(own) else {
            return;
        };
        let look = Look::of(ui);
        let text = match state {
            Button::Switch => "Switch",
            Button::Switching => "Switching…",
            Button::Failed(_) => "Failed",
        };
        let text = phrase(ui, text);
        let small = font(ui, 9.0);
        let measured = ui
            .painter()
            .layout_no_wrap(text.to_owned(), small.clone(), look.text);
        let size = vec2(measured.size().x + 12.0, 22.0);
        let left = pos2(title.right() + 8.0, title.center().y);
        let rect = Align2::LEFT_CENTER.anchor_size(left, size);

        let ready = self.buttons.iter().all(|own| own.1 != Button::Switching);
        let id = ui.scope_id().with(("switch", account.place));
        let sense = if ready {
            Sense::click()
        } else {
            Sense::hover()
        };
        let button = ui.interact(rect, id, sense);
        let name = account.title(ui);
        let label = fill(
            ui,
            "Use {account} as this device’s Codex account",
            &[("account", &name)],
        );
        let label = match state {
            Button::Failed(why) => format!("{label} · {}", phrase(ui, why)),
            _ => label,
        };
        button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ready, &label));
        if button.clicked() {
            self.clicked.set(Some(slot));
        }
        let over = ui.rect_contains_pointer(title.union(rect));
        if !(over && ready || button.has_focus() || state != Button::Switch) {
            return;
        }
        let failed = matches!(state, Button::Failed(_));
        let lit = ready && (button.hovered() || outlined(&button));
        let error = ui.visuals().error_fg_color;
        let (line, fill, color) = match (failed, lit) {
            (true, _) => (look.line(0.18), look.tint(error, 0.14), error),
            (_, true) => {
                let accent = |strength| look.tint(look.accent, strength);
                (accent(0.32), accent(0.075), look.accent)
            }
            _ => (look.line(0.18), look.overlay(0.05), look.text),
        };
        // What is behind it must not shine through its text.
        ui.painter().rect_filled(rect, 6.0, look.surface(1.0));
        bordered(ui.painter(), rect, 6.0, fill, (1.0, line));
        let middle = Align2::CENTER_CENTER;
        ui.painter().text(rect.center(), middle, text, small, color);
        button.on_hover_text(&label);
    }
}
