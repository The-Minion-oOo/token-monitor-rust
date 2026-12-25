//! Whether sessions show their titles, and which way their context gauge counts.

use super::profile_json::{self, Stored};
use crate::desktop_look::rows::{note, switch_row, undo_choices};
use crate::session_activity;
use eframe::egui::{Context, Id, Ui};
use serde::Serialize;
use serde_json::{Map, Value};
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const FILE_LIMIT: u64 = 4096;
const FIRST_RETRY: Duration = Duration::from_secs(2);
const LAST_RETRY: Duration = Duration::from_secs(5 * 60);
const TITLES_UNKNOWN: &str = "Could not read the saved settings. Session titles stay hidden.";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    show_titles: bool,
    context_left: bool,
    /// The file has a choice for titles that can't be read, so they are hidden.
    #[serde(skip)]
    titles_unknown: bool,
}

impl Saved {
    const UNREADABLE: Self = Self {
        show_titles: false,
        context_left: false,
        titles_unknown: true,
    };
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            show_titles: true,
            context_left: false,
            titles_unknown: false,
        }
    }
}

/// Reads each choice on its own, so an odd one leaves the other alone.
fn load(path: &Path) -> io::Result<Saved> {
    let choices: Map<String, Value> = match profile_json::read_limited(path, FILE_LIMIT) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Saved::default()),
        result => result?,
    };
    let titles = choices.get("showTitles").map_or(Some(true), Value::as_bool);
    let left = choices.get("contextLeft").and_then(Value::as_bool);
    Ok(Saved {
        show_titles: titles.unwrap_or(false),
        context_left: left.unwrap_or(false),
        titles_unknown: titles.is_none(),
    })
}

/// When to read a file again that could not be read.
struct Retry {
    at: Instant,
    wait: Duration,
    /// Another program can let go of the file while nothing else here needs a frame.
    wakes: bool,
}

impl Retry {
    fn after(wait: Duration, result: &io::Result<Saved>) -> Option<Self> {
        let wakes = match result {
            Ok(saved) if !saved.titles_unknown => return None,
            Ok(_) => false,
            Err(error) => error.kind() != io::ErrorKind::InvalidData,
        };
        Some(Self {
            at: Instant::now() + wait,
            wait,
            wakes,
        })
    }
}

fn state_id() -> Id {
    Id::unique("windows-session-display")
}

fn read(ctx: &Context) -> Saved {
    ctx.data(|data| data.get_temp(state_id()))
        .unwrap_or_default()
}

pub(super) fn titles_hidden(ui: &Ui) -> bool {
    !read(ui).show_titles
}

/// Whether the gauges show what is left of a context instead of what is used.
pub(super) fn context_left(ctx: &Context) -> bool {
    read(ctx).context_left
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
    retry: Option<Retry>,
}

impl Settings {
    pub(super) fn open(state_root: &Path, ctx: &Context, hidden: Arc<AtomicBool>) -> Self {
        let mut settings = Self {
            saved: Stored::open(state_root.join("session-display.json"), |_| {
                Ok(Saved::default())
            }),
            hidden,
            retry: None,
        };
        settings.read_file(FIRST_RETRY);
        settings.share(ctx);
        settings
    }

    /// Titles stay hidden while the choice can't be read.
    fn read_file(&mut self, wait: Duration) {
        let result = load(&self.saved.path);
        self.retry = Retry::after(wait, &result);
        self.saved.unreadable = result.is_err();
        self.saved.value = result.unwrap_or(Saved::UNREADABLE);
        self.saved.message = self.retry.as_ref().map(|_| TITLES_UNKNOWN);
    }

    #[cfg(test)]
    pub(super) fn retry_now(&mut self) {
        self.retry.as_mut().unwrap().at = Instant::now();
    }

    /// Reads the file again after a failed read. Returns true if that shows the titles.
    pub(super) fn retry(&mut self, ctx: &Context) -> bool {
        let Some(retry) = &self.retry else {
            return false;
        };
        let hidden = self.titles_hidden();
        if retry.at <= Instant::now() {
            let wait = (retry.wait * 2).min(LAST_RETRY);
            self.read_file(wait);
            self.share(ctx);
        }
        if let Some(retry) = self.retry.as_ref().filter(|retry| retry.wakes) {
            ctx.request_repaint_after(retry.at.saturating_duration_since(Instant::now()));
        }
        hidden != self.titles_hidden()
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
        let first = Saved::default().context_left;
        undo_choices(
            ui,
            "Context gauge shows",
            &mut next.context_left,
            &ways,
            first,
        );
        if next != before {
            next.titles_unknown = false;
        }
        if self.saved.save(next, load) {
            self.retry = Retry::after(FIRST_RETRY, &Ok(self.saved.value));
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
        titles_unknown: false,
    };
    ctx.data_mut(|data| data.insert_temp(state_id(), saved));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_look::rows::clicked as frame;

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

    fn write(root: &Path, text: &str) {
        std::fs::write(root.join("session-display.json"), text).unwrap();
    }

    #[test]
    fn an_odd_choice_leaves_the_other_alone() {
        let root = tempfile::tempdir().unwrap();
        let read = |text| {
            write(root.path(), text);
            let saved = load(&root.path().join("session-display.json")).unwrap();
            (saved.show_titles, saved.context_left, saved.titles_unknown)
        };
        assert_eq!(
            read(r#"{"showTitles":false,"contextLeft":"left"}"#),
            (false, false, false)
        );
        assert_eq!(
            read(r#"{"showTitles":"no","contextLeft":true}"#),
            (false, true, true)
        );
        assert_eq!(read(r#"{"showTitles":null}"#), (false, false, true));
        assert_eq!(read("{}"), (true, false, false));
    }

    #[test]
    fn titles_stay_hidden_until_the_choice_can_be_read() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        write(root.path(), r#"{"showTitles":true,"contextLeft":true}"#);
        let locked = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(root.path().join("session-display.json"))
            .unwrap();
        let hidden = Arc::new(AtomicBool::new(false));
        let mut settings = Settings::open(root.path(), &ctx, Arc::clone(&hidden));
        assert!(settings.titles_hidden() && hidden.load(Ordering::Relaxed));
        assert_eq!(settings.saved.message, Some(TITLES_UNKNOWN));
        assert!(!settings.retry(&ctx));

        settings.retry_now();
        assert!(!settings.retry(&ctx) && settings.titles_hidden());
        assert_eq!(settings.retry.as_ref().unwrap().wait, FIRST_RETRY * 2);
        drop(locked);
        settings.retry_now();
        assert!(settings.retry(&ctx));
        assert!(!settings.titles_hidden() && !hidden.load(Ordering::Relaxed));
        assert!(settings.saved.value.context_left && settings.saved.message.is_none());
        assert!(!settings.retry(&ctx) && settings.retry.is_none());
    }

    #[test]
    fn a_new_choice_replaces_a_damaged_file() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        for text in ["{", "[]", r#"{"showTitles":1}"#] {
            write(root.path(), text);
            let mut settings = Settings::open(root.path(), &ctx, Arc::default());
            assert!(settings.titles_hidden(), "{text}");
            let mut changed = false;
            frame(Some("Show session titles"), |ui| changed |= settings.ui(ui));
            assert!(changed && !settings.titles_hidden() && settings.retry.is_none());
            assert!(!Settings::open(root.path(), &ctx, Arc::default()).titles_hidden());
        }
    }
}
