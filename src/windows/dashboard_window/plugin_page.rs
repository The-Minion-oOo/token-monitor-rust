//! The pages that plugins add to the Dashboard window.

use crate::desktop_locale::phrase;
use crate::desktop_look::bold;
use crate::desktop_plugins::DashboardPage;
use eframe::egui::Ui;

pub(super) fn draw(ui: &mut Ui, page: DashboardPage) {
    ui.label(bold(ui, phrase(ui, page.title())));
}
