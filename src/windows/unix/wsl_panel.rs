//! Only Windows has WSL, so this part of the collection settings is empty.

use crate::usage::{Config, Tool};
use eframe::egui::Ui;

#[derive(Default)]
pub(super) struct Panel;

impl Panel {
    pub(super) fn follow(&mut self, _config: Config) {}

    pub(super) fn tools(&self) -> impl Iterator<Item = Tool> + '_ {
        std::iter::empty()
    }

    pub(super) fn ui(&mut self, _ui: &mut Ui) {}
}
