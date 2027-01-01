//! The button that signs Codex or the Antigravity CLI on this computer in to an account that was
//! added here.

use super::{Account, font};
use crate::desktop_locale::{fill, phrase};
use crate::desktop_look::{Look, bordered, outlined};
use crate::windows::codex_limits::account_switch::{Button, Buttons, Cli};
use eframe::egui::{self, Align2, Rect, Sense, Ui, pos2, vec2};
use std::cell::Cell;

/// The accounts that can be switched to, and the one that was clicked.
#[derive(Default)]
pub(in crate::windows) struct Switches {
    pub(super) buttons: Buttons,
    pub(super) clicked: Cell<Option<(Cli, u64)>>,
}

impl Switches {
    pub(super) fn new(buttons: Buttons) -> Self {
        Self {
            buttons,
            ..Self::default()
        }
    }

    /// Shows the button behind the title of an account while the pointer is over them or one
    /// has the focus, and for as long as there is something to say.
    pub(super) fn ui(&self, ui: &Ui, account: &Account, title: Rect) {
        let cli = Cli::of(account.provider);
        let own = self.buttons.iter().filter(|own| Some(own.0) == cli);
        let Some(&(cli, slot, state)) = own.clone().find(|own| Some(own.1) == account.slot) else {
            return;
        };
        let look = Look::of(ui);
        let text = phrase(ui, state.text());
        let small = font(ui, 9.0);
        let measured = ui
            .painter()
            .layout_no_wrap(text.to_owned(), small.clone(), look.text);
        let size = vec2(measured.size().x + 12.0, 22.0);
        let left = pos2(title.right() + 8.0, title.center().y);
        let rect = Align2::LEFT_CENTER.anchor_size(left, size);

        let ready = own.clone().all(|own| own.2 != Button::Switching);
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
            "Use {account} as this device’s {provider} account",
            &[("account", &name), ("provider", &cli.label())],
        );
        let label = match state {
            Button::Failed(why) => format!("{label} · {}", phrase(ui, why)),
            _ => label,
        };
        button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ready, &label));
        if button.clicked() {
            self.clicked.set(Some((cli, slot)));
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
