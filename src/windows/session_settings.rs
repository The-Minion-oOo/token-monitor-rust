//! Whether sessions show their titles, and which way their context gauge counts.

use super::profile_json::{self, Stored};
use crate::desktop_look::rows::{choices, note, switch_row};
use crate::session_activity;
use eframe::egui::{Context, Id, Ui};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const FILE_LIMIT: u64 = 4096;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct Saved {
    show_titles: bool,
    context_left: bool,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            show_titles: true,
            context_left: false,
        }
    }
}

fn load(path: &Path) -> io::Result<Saved> {
    match profile_json::read_limited(path, FILE_LIMIT) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Saved::default()),
        result => result,
    }
}

fn state_id() -> Id {
    Id::unique("windows-session-display")
}

fn read(ui: &Ui) -> Saved {
    ui.data(|data| data.get_temp(state_id()))
        .unwrap_or_default()
}

pub(super) fn titles_hidden(ui: &Ui) -> bool {
    !read(ui).show_titles
}

/// The percentage a gauge of this context shows. Its color follows what is left either way.
pub(super) fn context_percent(ui: &Ui, context: session_activity::Context) -> u8 {
    let left = context.percent_left();
    if read(ui).context_left {
        left
    } else {
        100 - left
    }
}

/// What a screen reader says about the gauge.
pub(super) fn context_text(ui: &Ui, context: session_activity::Context) -> String {
    let text = if read(ui).context_left {
        "{percent}% context left"
    } else {
        "{percent}% of context used"
    };
    let percent = context_percent(ui, context);
    crate::desktop_locale::fill(ui, text, &[("percent", &percent)])
}

pub(super) struct Settings {
    saved: Stored<Saved>,
    /// Tells the collector, so that it sends no titles.
    hidden: Arc<AtomicBool>,
}

impl Settings {
    pub(super) fn open(state_root: &Path, ctx: &Context, hidden: Arc<AtomicBool>) -> Self {
        let settings = Self {
            saved: Stored::open(state_root.join("session-display.json"), load),
            hidden,
        };
        settings.share(ctx);
        settings
    }

    fn share(&self, ctx: &Context) {
        self.hidden.store(self.titles_hidden(), Ordering::Relaxed);
        ctx.data_mut(|data| data.insert_temp(state_id(), self.saved.value));
    }

    pub(super) fn titles_hidden(&self) -> bool {
        !self.saved.value.show_titles
    }

    /// Returns true after titles were turned on or off.
    pub(super) fn ui(&mut self, ui: &mut Ui) -> bool {
        let before = self.saved.value;
        let mut next = before;
        switch_row(ui, "Show session titles", &mut next.show_titles);
        note(ui, "Hide session titles across all views.");
        let ways = [(false, "Used"), (true, "Remaining")];
        choices(ui, "Context gauge shows", &mut next.context_left, &ways);
        if self.saved.save(next, load) {
            self.share(ui.ctx());
            ui.ctx().request_repaint_of(super::dashboard_window::id());
        }
        if let Some(message) = self.saved.message {
            note(ui, message);
        }
        self.saved.value.show_titles != before.show_titles
    }
}

#[cfg(test)]
pub(super) fn set(ctx: &Context, show_titles: bool, context_left: bool) {
    let saved = Saved {
        show_titles,
        context_left,
    };
    ctx.data_mut(|data| data.insert_temp(state_id(), saved));
}

#[cfg(test)]
mod tests {
    use super::super::collection_settings::tests::frame;
    use super::*;

    #[test]
    fn titles_start_on_and_the_choices_survive_a_restart() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let hidden = Arc::new(AtomicBool::new(true));
        let mut settings = Settings::open(root.path(), &ctx, Arc::clone(&hidden));
        assert!(!hidden.load(Ordering::Relaxed) && !settings.titles_hidden());
        let press = |settings: &mut Settings, name| {
            let mut changed = false;
            frame(Some(name), |ui| changed |= settings.ui(ui));
            changed
        };
        assert!(!press(&mut settings, "Remaining"));
        assert!(press(&mut settings, "Show session titles"));
        assert!(hidden.load(Ordering::Relaxed) && settings.titles_hidden());

        let again = Arc::new(AtomicBool::new(false));
        let reopened = Settings::open(root.path(), &ctx, Arc::clone(&again));
        assert!(again.load(Ordering::Relaxed));
        assert!(reopened.titles_hidden() && reopened.saved.value.context_left);
    }
}
