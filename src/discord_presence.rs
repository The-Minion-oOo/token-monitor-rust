mod ipc;
mod worker;

use crate::desktop_locale::phrase;
use crate::desktop_look::rows;
use crate::desktop_ui::Compact;
use crate::profile_json;
use crate::scanner_report::Tool;
use chrono::{Local, NaiveDate, Utc};
use eframe::egui::{Context, Ui};
use ipc::Endpoint;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use worker::{Request, State, Worker};

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(super) struct Activity {
    #[serde(rename = "type")]
    kind: u8,
    details: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timestamps: Option<Timestamps>,
    #[serde(skip_serializing_if = "Option::is_none")]
    buttons: Option<[Button; 1]>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
struct Timestamps {
    start: i64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
struct Button {
    label: &'static str,
    url: &'static str,
}

impl Activity {
    fn running_since(mut self, start: i64) -> Self {
        self.timestamps = Some(Timestamps { start });
        self.buttons = Some([Button {
            label: "View on GitHub",
            url: "https://github.com/The-Minion-oOo/token-monitor-rust",
        }]);
        self
    }
}

pub(crate) struct Today {
    day: NaiveDate,
    tokens: u128,
    compact: Compact,
    tool: Option<Tool>,
    estimate: Option<String>,
}

impl Today {
    pub(crate) fn new(
        day: NaiveDate,
        tokens: u128,
        counts: impl Iterator<Item = (Tool, u128)>,
        estimate: Option<String>,
        compact: Compact,
    ) -> Option<Self> {
        if day != Local::now().date_naive() {
            return None;
        }
        let tool = counts
            .filter(|(_, tokens)| *tokens != 0)
            .max_by_key(|&(tool, tokens)| (tokens, std::cmp::Reverse(tool)))
            .map(|(tool, _)| tool);
        Some(Self {
            day,
            tokens,
            compact,
            tool,
            estimate,
        })
    }

    #[cfg(not(app))]
    pub(crate) fn from_report(report: &crate::scanner_report::ModelReport) -> Option<Self> {
        let counts = report
            .tools
            .iter()
            .map(|(&tool, usage)| (tool, u128::from(usage.tokens.total())));
        let tokens = counts.clone().map(|(_, tokens)| tokens).sum();
        let (cost, unpriced) = report.pricing_totals();
        let estimate =
            (unpriced == 0 && cost.is_finite() && cost >= 0.0).then(|| format!("${cost:.2} USD"));
        Self::new(report.day, tokens, counts, estimate, Compact::default())
    }

    fn activity(&self, include_tool: bool, include_estimate: bool) -> Activity {
        let details = if self.tokens == 0 {
            "No usage today".into()
        } else {
            let tokens = self.compact.count(self.tokens);
            match self.tool.filter(|_| include_tool) {
                Some(tool) => format!("{} · {tokens} tokens", tool.name()),
                None => format!("{tokens} tokens today"),
            }
        };
        let state = self
            .estimate
            .as_ref()
            .filter(|_| include_estimate)
            .map(|price| format!("Estimated {price} today"));
        Activity {
            kind: 0,
            details,
            state,
            timestamps: None,
            buttons: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Saved {
    enabled: bool,
    application: Option<u64>,
    include_tool: bool,
    include_estimate: bool,
    /// Counts the other devices on the Hub too.
    all_devices: bool,
    /// How long the app runs, and a button to its page.
    include_app: bool,
}

fn application_id(value: &str) -> Option<u64> {
    let value = value.trim();
    if value.len() > 20 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok().filter(|id| *id != 0)
}

pub(crate) struct Presence {
    path: PathBuf,
    lock_file: &'static str,
    endpoint: Endpoint,
    owner: Option<profile_json::DirectoryLock>,
    saved: Saved,
    application_input: String,
    preferences_error: bool,
    unsaved_opt_out: bool,
    worker: Option<Worker>,
    worker_failed: bool,
    state: State,
    activation: u64,
    started_at: Option<i64>,
    published_request: Option<Request>,
}

impl Presence {
    pub(crate) fn open(profile: &Path, benchmark: bool) -> Self {
        let (file, lock_file) = if benchmark {
            (
                "discord-presence-fixture.json",
                "discord-presence-fixture.lock",
            )
        } else {
            ("discord-presence.json", "discord-presence.lock")
        };
        let path = profile.join(file);
        let read = profile_json::read(&path);
        let preferences_error = read.is_err();
        let saved: Saved = read.unwrap_or_default();
        Self {
            endpoint: Endpoint::for_mode(benchmark),
            path,
            lock_file,
            owner: None,
            saved,
            application_input: saved
                .application
                .map(|id| id.to_string())
                .unwrap_or_default(),
            preferences_error,
            unsaved_opt_out: false,
            worker: None,
            worker_failed: false,
            state: State::Idle,
            activation: 0,
            started_at: None,
            published_request: None,
        }
    }

    pub(crate) fn enabled(&self) -> bool {
        self.saved.enabled && !matches!(self.endpoint, Endpoint::Disabled)
    }

    #[cfg(app)]
    pub(crate) fn counts_all(&self) -> bool {
        self.saved.all_devices
    }

    fn claim(&mut self) -> bool {
        if self.owner.is_some() {
            return true;
        }
        self.owner = self
            .path
            .parent()
            .and_then(|profile| profile_json::lock_directory(profile, self.lock_file).ok());
        if self.owner.is_none() {
            return false;
        }
        let read = profile_json::read(&self.path);
        self.preferences_error = read.is_err();
        let saved: Saved = read.unwrap_or_default();
        if saved.enabled || saved.application != self.saved.application {
            self.application_input = saved
                .application
                .map(|id| id.to_string())
                .unwrap_or_default();
        }
        self.saved = saved;
        true
    }

    fn change(&mut self, request: Option<Request>) {
        if self.published_request != request {
            if let Some(worker) = &self.worker {
                worker.change(request.clone());
            }
            self.published_request = request;
        }
    }

    fn save(&mut self, next: Saved) {
        if self.saved == next {
            return;
        }
        let previous = self.saved;
        if !self.claim() {
            self.preferences_error = true;
            return;
        }
        if previous != self.saved {
            return;
        }
        let opting_out = self.saved.enabled && !next.enabled;
        if opting_out {
            self.saved = next;
            self.started_at = None;
            self.change(None);
        }
        self.preferences_error = profile_json::write(&self.path, &next).is_err();
        if self.preferences_error {
            self.unsaved_opt_out |= opting_out;
        } else {
            self.unsaved_opt_out = false;
            if next.enabled && !previous.enabled {
                self.started_at = Some(Utc::now().timestamp_millis());
            }
            self.saved = next;
            self.activation = self.activation.wrapping_add(1);
            self.worker_failed = false;
        }
    }

    pub(crate) fn update(&mut self, ctx: &Context, today: Option<Today>) -> bool {
        let previous = self.state;
        if let Some(state) = self.worker.as_ref().and_then(Worker::status) {
            self.state = state;
        }
        if !self.enabled() || self.worker_failed {
            return self.state != previous;
        }
        if self.owner.is_none() {
            if self.preferences_error {
                return self.state != previous;
            }
            if !self.claim() {
                self.preferences_error = true;
                return true;
            }
        }
        let request = match (self.saved.enabled, self.saved.application, today) {
            (true, Some(application), Some(today)) if application != 0 => Some(Request {
                activation: self.activation,
                application,
                day: today.day,
                expires: crate::hub_wire::usage_window_ends(today.day)[0],
                activity: {
                    let started = *self
                        .started_at
                        .get_or_insert_with(|| Utc::now().timestamp_millis());
                    let activity =
                        today.activity(self.saved.include_tool, self.saved.include_estimate);
                    if self.saved.include_app {
                        activity.running_since(started)
                    } else {
                        activity
                    }
                },
            }),
            _ => None,
        };
        if request.is_some() && self.worker.is_none() {
            self.worker = Worker::start(ctx.clone(), self.endpoint).ok();
            if self.worker.is_none() {
                self.worker_failed = true;
                return true;
            }
        }
        self.change(request);
        self.state != previous
    }

    /// `hub` is whether there can be other devices.
    pub(crate) fn settings(&mut self, ui: &mut Ui, today: Option<Today>, hub: bool) {
        let mut next = self.saved;
        let application = application_id(&self.application_input);
        ui.add_enabled_ui(next.enabled || application.is_some(), |ui| {
            let label = "Discord Rich Presence";
            rows::switch_row_named(ui, label, "Share usage with Discord", &mut next.enabled);
        });
        rows::note(
            ui,
            if application.is_some() {
                "Show today's tokens, cost, and most-used AI tool in your Discord activity."
            } else {
                "Show today's tokens, cost, and most-used AI tool in your Discord activity. Add an application ID below to turn this on."
            },
        );
        if !self.saved.enabled {
            next.application = application;
        }
        rows::fold_row(ui, "Application ID and details", "", None, |ui| {
            ui.add_enabled_ui(!next.enabled, |ui| {
                let label = "Discord application ID";
                let id = rows::text_edit(&mut self.application_input)
                    .hint_text(phrase(ui, "Application ID"));
                rows::field(ui, label, id);
            });
            rows::switch_row(ui, "Include most-used tool", &mut next.include_tool);
            rows::switch_row(ui, "Include estimated cost", &mut next.include_estimate);
            rows::switch_row(
                ui,
                "Include running time and app link",
                &mut next.include_app,
            );
            if hub {
                rows::switch_row(ui, "Count all devices", &mut next.all_devices);
            }
            if let Some(today) = &today {
                let preview = today.activity(next.include_tool, next.include_estimate);
                rows::note(ui, "Activity preview");
                ui.label(preview.details);
                if let Some(state) = preview.state {
                    ui.label(state);
                } else if next.include_estimate {
                    rows::note(ui, "A complete estimate is unavailable.");
                }
            } else {
                rows::note(ui, "Today’s usage is unavailable.");
            }
        });
        // Save on a consent or field choice, not on each edit of the application ID.
        let choices = |saved: &Saved| {
            let Saved {
                enabled,
                include_tool,
                include_estimate,
                all_devices,
                include_app,
                ..
            } = *saved;
            [
                enabled,
                include_tool,
                include_estimate,
                all_devices,
                include_app,
            ]
        };
        if choices(&next) != choices(&self.saved) {
            self.save(next);
            ui.ctx().request_repaint();
        }
        if self.unsaved_opt_out {
            rows::note(
                ui,
                "Sharing stopped for this session. The change could not be saved.",
            );
            if ui.button(phrase(ui, "Retry saving")).clicked() {
                self.unsaved_opt_out = profile_json::write(&self.path, &self.saved).is_err();
                self.preferences_error = self.unsaved_opt_out;
            }
        } else if self.preferences_error || self.worker_failed {
            rows::note(ui, "Discord sharing is unavailable.");
            if ui.button(phrase(ui, "Retry access")).clicked() {
                self.preferences_error = false;
                self.worker_failed = false;
                ui.ctx().request_repaint();
            }
        } else if self.saved.enabled {
            let state = match self.state {
                State::Idle => "Waiting for Today’s usage",
                State::Connecting => "Connecting to Discord…",
                State::Sharing => "Sharing activity",
                State::Waiting => "Waiting for Discord",
            };
            rows::note(ui, state);
        }
    }

    pub(crate) fn evidence(&self) -> &'static str {
        match self.state {
            State::Idle => "idle",
            State::Connecting => "connecting",
            State::Sharing => "sharing",
            State::Waiting => "waiting",
        }
    }

    pub(crate) fn fixture_sharing(&mut self, enabled: bool) {
        if matches!(self.endpoint, Endpoint::Fixture(_)) {
            self.save(Saved {
                enabled,
                ..self.saved
            });
        }
    }
}

impl Drop for Presence {
    fn drop(&mut self) {
        // Complete the clear while this process still owns the profile.
        self.worker.take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_locale::Language;
    use crate::desktop_ui::Units;

    #[test]
    fn activity_shares_only_the_selected_local_summary_fields() {
        let day = Local::now().date_naive();
        let today = Today::new(
            day,
            350,
            [(Tool::Codex, 140), (Tool::Claude, 210)].into_iter(),
            Some("$0.20 USD".into()),
            Compact::default(),
        )
        .unwrap();
        assert_eq!(today.activity(false, false).details, "350 tokens today");
        assert_eq!(today.activity(false, false).state, None);
        let expanded = today.activity(true, true);
        assert_eq!(expanded.details, "Claude · 350 tokens");
        assert_eq!(expanded.state.as_deref(), Some("Estimated $0.20 USD today"));
        let read = |day, tokens, compact| Today::new(day, tokens, [].into_iter(), None, compact);
        assert!(read(day.pred_opt().unwrap(), 350, Compact::default()).is_none());
        let zero = read(day, 0, Compact::default()).unwrap();
        assert_eq!(zero.activity(true, true).details, "No usage today");
        let japanese = Compact {
            units: Units::Localized,
            language: Language::Japanese,
        };
        let localized = read(day, 12_340, japanese).unwrap();
        assert_eq!(
            localized.activity(false, false).details,
            "1.23万 tokens today"
        );
    }

    #[test]
    fn configuration_cannot_restore_sharing_with_stale_consent() {
        assert_eq!(
            application_id(" 1500000000000000001 "),
            Some(1500000000000000001)
        );
        for invalid in ["", "0", "-1", "+1", "18446744073709551616", "a42"] {
            assert_eq!(application_id(invalid), None);
        }
        let profile = tempfile::tempdir().unwrap();
        let saved = Saved {
            enabled: true,
            application: Some(1),
            ..Saved::default()
        };
        let mut primary = Presence::open(profile.path(), false);
        primary.save(saved);
        let mut second = Presence::open(profile.path(), false);
        primary.save(Saved {
            enabled: false,
            ..saved
        });
        second.save(Saved {
            include_estimate: true,
            ..saved
        });
        assert!(second.preferences_error);
        drop(primary);
        second.save(Saved {
            include_estimate: true,
            ..saved
        });
        assert!(!second.saved.enabled);
        assert!(!second.saved.include_estimate);
        assert!(!Presence::open(profile.path(), false).saved.enabled);
    }

    #[test]
    fn claimed_existing_consent_shows_its_saved_application() {
        let directory = tempfile::tempdir().unwrap();
        let mut first = Presence::open(directory.path(), false);
        let saved = Saved {
            application: Some(1),
            ..Saved::default()
        };
        first.save(saved);
        let mut second = Presence::open(directory.path(), false);
        second.application_input = "2".into();
        first.save(Saved {
            enabled: true,
            ..saved
        });
        drop(first);
        second.save(Saved {
            enabled: true,
            application: Some(2),
            ..saved
        });
        assert_eq!(second.saved.application, Some(1));
        assert_eq!(second.application_input, "1");
    }
}
