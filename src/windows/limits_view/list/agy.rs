//! The accounts of the Antigravity CLI in the settings.

use super::{List, Parts, add_button, movable, move_account, tag};
use crate::desktop_locale::{fill, phrase};
use crate::desktop_look::{Look, rows};
use crate::windows::agy_accounts::Saved;
use crate::windows::codex_limits::account_switch::Button;
use crate::windows::limit_providers::Entry;
use crate::windows::limit_settings::{account_label, account_mark, look_alike, masks_emails};
use eframe::egui::{self, RichText, Ui};

impl List {
    /// Returns whether something changed for the checks.
    pub(super) fn agy_accounts(
        &mut self,
        ui: &mut Ui,
        entry: &'static Entry,
        parts: &mut Parts,
    ) -> bool {
        let mut changed = false;
        rows::frame(ui, |ui| {
            let mut saved = parts.agy.saved().to_vec();
            saved.sort_by_key(|own| {
                parts
                    .providers
                    .account_place(own.slot)
                    .unwrap_or(usize::MAX)
            });
            let slots: Vec<_> = saved.iter().map(|own| own.slot).collect();
            let current = parts.agy.current().map(str::to_owned);
            // The CLI can also have an account that isn't saved here.
            let other = current.as_ref().filter(|email| {
                let known = |own: &Saved| own.email == **email;
                !saved.iter().any(known)
            });
            if let Some(email) = other {
                ui.horizontal_wrapped(|ui| {
                    ui.label(crate::desktop_look::bold(
                        ui,
                        account_label(ui.ctx(), email),
                    ));
                    rows::row_end(ui, 120.0, |ui| in_use(ui));
                });
            }
            for (index, own) in saved.iter().enumerate() {
                let emails = saved.iter().map(|own| own.email.as_str());
                let mut name = account_label(ui.ctx(), &own.email).into_owned();
                if masks_emails(ui.ctx()) && look_alike(&own.email, emails) {
                    name = format!("{name} · {}", account_mark(own.slot));
                }
                let used = current.as_ref() == Some(&own.email);
                ui.push_id(own.slot, |ui| {
                    let moved = movable(ui, &slots, index, &name, |ui| {
                        changed |= self.agy_account(ui, (own.slot, &name, used), parts);
                    });
                    changed |= move_account(parts, &slots, moved);
                });
            }
            if parts.agy.signing_in() {
                parts.agy.sign_in_ui(ui);
            } else if add_button(ui, entry) {
                self.close();
                parts.agy.add(ui.ctx());
            }
            if let Some(message) = parts.agy.message() {
                rows::note(ui, message);
            }
            rows::note(
                ui,
                "Runs the sign-in of the installed Antigravity CLI in a new folder of this app. The login the CLI uses stays as it is until you switch.",
            );
        });
        changed
    }

    fn agy_account(
        &mut self,
        ui: &mut Ui,
        (slot, name, used): (u64, &str, bool),
        parts: &mut Parts,
    ) -> bool {
        let paused = parts.providers.is_paused(slot);
        let mut changed = false;
        ui.label(crate::desktop_look::bold(ui, name));
        let confirming = self.removing == Some(slot);
        rows::row_end(ui, if confirming { 190.0 } else { 200.0 }, |ui| {
            if confirming {
                let confirm = RichText::new(phrase(ui, "Confirm remove"));
                let confirm = confirm.color(ui.visuals().error_fg_color);
                if ui.button(confirm).clicked() {
                    self.close();
                    parts.agy.remove(slot, ui.ctx());
                }
                if ui.button(phrase(ui, "Cancel")).clicked() {
                    self.close();
                }
                return;
            }
            rows::more_menu(ui, "Account actions", |ui| {
                let pause = if paused {
                    "Resume account"
                } else {
                    "Pause account"
                };
                if ui.button(phrase(ui, pause)).clicked() {
                    ui.close();
                    changed |= parts.providers.set_paused(slot, !paused).is_ok();
                }
                let remove = egui::Button::new(phrase(ui, "Remove account"));
                if ui.add_enabled(!parts.agy.busy(), remove).clicked() {
                    ui.close();
                    self.close();
                    self.removing = Some(slot);
                }
            });
            if used {
                in_use(ui);
            } else if let Some((_, state)) = parts
                .agy
                .buttons(|slot| parts.providers.is_paused(slot))
                .into_iter()
                .find(|own| own.0 == slot)
            {
                let idle = !parts.agy.busy();
                let text = match state {
                    Button::Switching => state.text(),
                    _ => Button::Switch.text(),
                };
                let button = ui.add_enabled(idle, egui::Button::new(phrase(ui, text)).small());
                let label = fill(
                    ui,
                    "Use {account} as this device’s {provider} account",
                    &[("account", &name), ("provider", &"Antigravity CLI")],
                );
                button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, idle, &label));
                if button.on_hover_text(&label).clicked() {
                    parts.agy.switch(slot, ui.ctx());
                }
            }
            let state = parts.accounts.iter().find(|own| own.slot == Some(slot));
            let (status, color) = match state.map(tag) {
                // The account in use is read whatever was chosen here.
                _ if paused && !used => ("Account paused", Look::of(ui).muted),
                Some(((text, level), _)) => (text, level.color(ui)),
                None => return,
            };
            ui.label(RichText::new(phrase(ui, status)).small().color(color));
        });
        changed
    }
}

fn in_use(ui: &mut Ui) {
    let text = RichText::new(phrase(ui, "In use here")).small();
    ui.label(text.color(Look::of(ui).accent));
}
