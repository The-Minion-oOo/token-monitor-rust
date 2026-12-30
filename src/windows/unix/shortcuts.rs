//! Linux desktops give an app no shortcut that works everywhere. Their own settings can start the
//! app again instead, which shows its window.

use super::Action;
use crate::desktop_look::rows::note;
use eframe::egui::{Context, Ui};
use std::path::Path;
use std::sync::mpsc::Sender;

pub(super) struct Settings {}

impl Settings {
    pub(super) fn open(
        _root: &Path,
        _sender: Sender<Action>,
        _ctx: Context,
        _benchmark: bool,
    ) -> Self {
        Self {}
    }

    pub(super) fn is_recording(&self) -> bool {
        false
    }

    pub(super) fn stop_recording(&mut self) {}

    pub(super) fn ui(&mut self, ui: &mut Ui) {
        note(
            ui,
            "Set a shortcut in the keyboard settings of your desktop. Starting the app again shows its window.",
        );
    }
}
