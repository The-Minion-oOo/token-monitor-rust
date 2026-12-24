mod data;
mod worker;

use crate::desktop_locale::{fill, phrase};
use crate::desktop_look::{icons, rows};
use chrono::Local;
use data::PROVIDERS;
use eframe::egui::{self, Context, RichText, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use worker::{Report, Request, Source, Worker};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum Refresh {
    #[default]
    Manual,
    OneMinute,
    TwoMinutes,
    FiveMinutes,
    FifteenMinutes,
    ThirtyMinutes,
}

impl Refresh {
    const ALL: [Self; 6] = [
        Self::Manual,
        Self::OneMinute,
        Self::TwoMinutes,
        Self::FiveMinutes,
        Self::FifteenMinutes,
        Self::ThirtyMinutes,
    ];

    fn minutes(self) -> Option<u64> {
        Some(match self {
            Self::Manual => return None,
            Self::OneMinute => 1,
            Self::TwoMinutes => 2,
            Self::FiveMinutes => 5,
            Self::FifteenMinutes => 15,
            Self::ThirtyMinutes => 30,
        })
    }

    fn label(self) -> String {
        match self.minutes() {
            None => "Manual".into(),
            Some(1) => "Every minute".into(),
            Some(minutes) => format!("Every {minutes} minutes"),
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Saved {
    enabled: bool,
    refresh: Refresh,
    hidden: Vec<String>,
    order: Vec<String>,
}

impl Saved {
    fn ordered(&self) -> Vec<usize> {
        let mut ordered = Vec::with_capacity(PROVIDERS.len());
        for id in self
            .order
            .iter()
            .map(String::as_str)
            .chain(PROVIDERS.iter().map(|provider| provider.id))
        {
            if let Some(index) = PROVIDERS.iter().position(|provider| provider.id == id)
                && !ordered.contains(&index)
            {
                ordered.push(index);
            }
        }
        ordered
    }

    fn shown(&self) -> Vec<usize> {
        self.ordered()
            .into_iter()
            .filter(|&index| !self.hidden.iter().any(|id| id == PROVIDERS[index].id))
            .collect()
    }
}

pub(crate) struct Status {
    path: PathBuf,
    source: Source,
    saved: Saved,
    settings_error: bool,
    owner: Option<File>,
    visible: bool,
    active: bool,
    worker: Option<Worker>,
    sequence: u64,
    pending: Option<u64>,
    previous: Option<Instant>,
    report: Option<Report>,
    unavailable: bool,
}

impl Status {
    pub(crate) fn open(profile: &Path, benchmark: bool) -> Self {
        let path = profile.join("provider-status.json");
        let saved = crate::profile_json::read(&path);
        let settings_error = saved.is_err();
        Self {
            path,
            source: if benchmark {
                Source::Fixture(profile.join("provider-status-fixture.json"))
            } else {
                Source::Public
            },
            saved: saved.unwrap_or_default(),
            settings_error,
            owner: None,
            visible: false,
            active: false,
            worker: None,
            sequence: 0,
            pending: None,
            previous: None,
            report: None,
            unavailable: false,
        }
    }

    fn cancel(&mut self) {
        if self.pending.take().is_some()
            && let Some(worker) = &self.worker
        {
            worker.request.send_replace(None);
        }
    }

    fn claim(&mut self) -> bool {
        if self.owner.is_some() {
            return true;
        }
        self.owner = self.path.parent().and_then(|profile| {
            crate::profile_json::lock_directory(profile, "provider-status.lock").ok()
        });
        if self.owner.is_none() {
            return false;
        }
        let current = crate::profile_json::read(&self.path);
        self.settings_error = current.is_err();
        self.saved = current.unwrap_or_default();
        true
    }

    fn save(&mut self, next: Saved) {
        if self.saved == next {
            return;
        }
        let previous = self.saved.clone();
        if !self.claim() {
            self.settings_error = true;
            return;
        }
        if self.saved != previous {
            return;
        }
        self.settings_error = crate::profile_json::write(&self.path, &next).is_err();
        if self.settings_error {
            return;
        }
        if self.saved.enabled != next.enabled || self.saved.hidden != next.hidden {
            self.cancel();
            self.previous = None;
            self.report = None;
            self.unavailable = false;
        }
        self.saved = next;
    }

    pub(crate) fn update(&mut self, ctx: &Context, visible: bool) -> bool {
        if visible && !self.visible && self.saved.enabled {
            self.claim();
        }
        self.visible = visible;
        let active = visible && self.saved.enabled && self.owner.is_some();
        let mut changed = active != self.active;
        self.active = active;
        if !active {
            self.cancel();
        }
        if let Some(worker) = &self.worker {
            for report in worker.reports.try_iter() {
                if self.pending == Some(report.revision) {
                    self.pending = None;
                    self.previous = Some(Instant::now());
                    self.report = Some(report);
                    self.unavailable = false;
                    changed = true;
                }
            }
        }
        if active
            && self.pending.is_none()
            && let Some(wait) = until_next(self.saved.refresh, self.previous, Instant::now())
        {
            if wait.is_zero() {
                changed |= self.check(ctx);
            } else {
                ctx.request_repaint_after(wait);
            }
        }
        changed
    }

    /// Whether the last check worked, once it has ended.
    #[cfg(windows)]
    pub(crate) fn outcome(&self) -> Option<bool> {
        self.pending.is_none().then_some(!self.unavailable)
    }

    pub(crate) fn check(&mut self, ctx: &Context) -> bool {
        if !self.active || self.pending.is_some() {
            return false;
        }
        let sources = self.saved.shown();
        if sources.is_empty() {
            return false;
        }
        if self.worker.is_none() {
            self.worker = Worker::start(ctx.clone(), self.source.clone()).ok();
        }
        let Some(worker) = &self.worker else {
            self.previous = Some(Instant::now());
            self.unavailable = true;
            return true;
        };
        self.sequence += 1;
        let revision = self.sequence;
        if worker
            .request
            .send(Some(Request { revision, sources }))
            .is_err()
        {
            self.worker = None;
            self.previous = Some(Instant::now());
            self.unavailable = true;
        } else {
            self.pending = Some(revision);
        }
        true
    }

    pub(crate) fn settings(&mut self, ui: &mut Ui) {
        let mut next = self.saved.clone();
        rows::switch_row(ui, "Enable provider status", &mut next.enabled);
        rows::note(
            ui,
            "Checks use the selected providers’ public status pages.",
        );
        ui.add_enabled_ui(next.enabled, |ui| {
            rows::menu_with(ui, "Refresh status", &next.refresh.label(), |ui| {
                for choice in Refresh::ALL {
                    ui.selectable_value(&mut next.refresh, choice, phrase(ui, &choice.label()));
                }
            });
            let mut ordered = next.ordered();
            let mut move_to = None;
            for (position, &index) in ordered.iter().enumerate() {
                let provider = &PROVIDERS[index];
                ui.push_id(provider.id, |ui| {
                    let mut shown = !next.hidden.iter().any(|id| id == provider.id);
                    rows::row(ui, provider.label, None, 80.0, |ui, _| {
                        if rows::switch(ui, provider.label, &mut shown) {
                            next.hidden.retain(|id| id != provider.id);
                            if !shown {
                                next.hidden.push(provider.id.into());
                            }
                        }
                        for (icon, way, enabled, target) in [
                            (
                                icons::CHEVRON_DOWN,
                                "Move {name} down",
                                position + 1 < ordered.len(),
                                position + 1,
                            ),
                            (
                                icons::CHEVRON_UP,
                                "Move {name} up",
                                position > 0,
                                position.wrapping_sub(1),
                            ),
                        ] {
                            let name = fill(ui, way, &[("name", &provider.label)]);
                            let button =
                                ui.add_enabled_ui(enabled, |ui| rows::icon_button(ui, icon, &name));
                            if button.inner.clicked() {
                                move_to = Some((position, target));
                            }
                        }
                    });
                });
            }
            if let Some((from, to)) = move_to {
                ordered.swap(from, to);
                next.order = ordered
                    .iter()
                    .map(|&index| PROVIDERS[index].id.into())
                    .collect();
            }
            if !next.order.is_empty() && ui.button(phrase(ui, "Reset provider order")).clicked() {
                next.order.clear();
            }
        });
        self.save(next);
        if self.settings_error {
            if self.owner.is_none() {
                ui.label(phrase(
                    ui,
                    "Provider status settings are in use or unavailable.",
                ));
            } else {
                ui.label(phrase(
                    ui,
                    "Could not read or save provider status settings.",
                ));
            }
        }
    }

    pub(crate) fn page(&mut self, ui: &mut Ui) {
        ui.heading(phrase(ui, "Provider status"));
        if !self.saved.enabled {
            ui.label(phrase(
                ui,
                "Enable provider status in Settings to check public status pages.",
            ));
            return;
        }
        if self.owner.is_none() {
            ui.label(phrase(
                ui,
                "Provider status is in use or its settings folder is unavailable.",
            ));
            if ui.button(phrase(ui, "Retry access")).clicked() {
                self.claim();
                ui.ctx().request_repaint();
            }
            return;
        }
        let sources = self.saved.shown();
        if sources.is_empty() {
            ui.label(phrase(ui, "Choose a provider in Settings."));
            return;
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    self.pending.is_none(),
                    egui::Button::new(phrase(ui, "Check now")),
                )
                .clicked()
            {
                self.check(ui.ctx());
            }
            if self.pending.is_some() {
                ui.spinner();
                ui.label(phrase(ui, "Checking status…"));
            } else if self.unavailable {
                ui.label(phrase(ui, "Could not start the status check."));
            } else if let Some(report) = &self.report {
                let time = report.checked.with_timezone(&Local);
                let time = time.format("%Y-%m-%d %H:%M");
                ui.small(fill(ui, "Checked {time}", &[("time", &time)]));
            }
        });
        egui::ScrollArea::vertical()
            .id_salt("provider-status")
            .show(ui, |ui| {
                for index in sources {
                    let provider = &PROVIDERS[index];
                    let reading = self
                        .report
                        .as_ref()
                        .and_then(|report| report.readings.get(&index));
                    ui.separator();
                    ui.horizontal_wrapped(|ui| {
                        ui.hyperlink_to(provider.label, provider.page);
                        let label = match reading {
                            Some(Some(reading))
                                if reading.maintenance_active
                                    && reading.health == data::Health::Operational =>
                            {
                                "Maintenance in progress"
                            }
                            Some(Some(reading)) => reading.health.label(),
                            Some(None) => "Status unavailable",
                            None => "Waiting for first check",
                        };
                        ui.label(RichText::new(phrase(ui, label)).strong());
                    });
                    if let Some(Some(reading)) = reading {
                        if let Some(title) = &reading.incident {
                            ui.label(title);
                        }
                        if reading.incidents != 0 {
                            let text = if reading.incidents == 1 {
                                "{count} open incident"
                            } else {
                                "{count} open incidents"
                            };
                            ui.small(fill(ui, text, &[("count", &reading.incidents)]));
                        }
                        if reading.maintenance_active && reading.health != data::Health::Operational
                        {
                            ui.small(phrase(ui, "Maintenance in progress"));
                        }
                        if reading.scheduled_maintenance != 0 {
                            let count = reading.scheduled_maintenance;
                            let text = "Scheduled maintenance ({count})";
                            ui.small(fill(ui, text, &[("count", &count)]));
                        }
                        if !reading.components.is_empty() {
                            ui.small(reading.components.join(", "));
                        }
                    }
                }
            });
    }

    pub(crate) fn evidence(&self) -> Value {
        let rows = self
            .saved
            .shown()
            .into_iter()
            .map(|index| {
                let reading = self
                    .report
                    .as_ref()
                    .and_then(|report| report.readings.get(&index));
                (
                    PROVIDERS[index].id.to_owned(),
                    match reading {
                        Some(Some(reading)) => json!(reading),
                        Some(None) => json!({ "health": "unavailable" }),
                        None => Value::Null,
                    },
                )
            })
            .collect::<serde_json::Map<_, _>>();
        json!({
            "enabled": self.saved.enabled,
            "active": self.active,
            "pending": self.pending.is_some(),
            "revision": self.report.as_ref().map(|report| report.revision),
            "refresh": self.saved.refresh,
            "rows": rows,
        })
    }
}

fn until_next(refresh: Refresh, previous: Option<Instant>, now: Instant) -> Option<Duration> {
    let Some(previous) = previous else {
        return Some(Duration::ZERO);
    };
    refresh.minutes().map(|minutes| {
        (previous + Duration::from_secs(minutes * 60)).saturating_duration_since(now)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use tokio::sync::watch;

    #[test]
    fn scheduling_refreshes_once_in_manual_mode_and_waits_until_due_otherwise() {
        let start = Instant::now();
        assert_eq!(
            until_next(Refresh::Manual, None, start),
            Some(Duration::ZERO)
        );
        assert_eq!(until_next(Refresh::Manual, Some(start), start), None);
        let minute = Duration::from_secs(60);
        assert_eq!(
            until_next(Refresh::OneMinute, Some(start), start),
            Some(minute)
        );
        assert_eq!(
            until_next(Refresh::OneMinute, Some(start), start + minute),
            Some(Duration::ZERO)
        );
    }

    #[test]
    fn only_visible_enabled_sources_accept_the_current_completion() {
        let profile = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut status = Status::open(profile.path(), true);
        let (request, desired) = watch::channel(None);
        let (sender, reports) = mpsc::channel();
        status.worker = Some(Worker { request, reports });
        status.update(&ctx, true);
        assert!(desired.borrow().is_none());

        status.save(Saved {
            enabled: true,
            hidden: vec!["openai".into()],
            ..Saved::default()
        });
        status.update(&ctx, false);
        assert!(desired.borrow().is_none());
        status.update(&ctx, true);
        let first = desired.borrow().clone().unwrap();
        assert_eq!(first.sources.len(), PROVIDERS.len() - 1);
        assert!(
            first
                .sources
                .iter()
                .all(|&index| PROVIDERS[index].id != "openai")
        );
        assert!(!status.check(&ctx));

        status.update(&ctx, false);
        assert!(desired.borrow().is_none());
        let make_report = |revision| Report {
            revision,
            checked: chrono::Utc::now(),
            readings: Default::default(),
        };
        sender.send(make_report(first.revision)).unwrap();
        status.update(&ctx, true);
        let next = desired.borrow().clone().unwrap();
        assert_ne!(first.revision, next.revision);
        assert!(status.report.is_none());
        sender.send(make_report(next.revision)).unwrap();
        status.update(&ctx, true);
        assert_eq!(status.report.as_ref().unwrap().revision, next.revision);
        assert!(status.pending.is_none());

        let mut saved = status.saved.clone();
        saved.hidden = PROVIDERS
            .iter()
            .map(|provider| provider.id.to_owned())
            .collect();
        status.save(saved);
        status.update(&ctx, true);
        assert!(!status.check(&ctx));
        assert!(status.report.is_none());
        assert!(Status::open(profile.path(), true).saved.shown().is_empty());
    }

    #[test]
    fn saved_order_ignores_unknown_and_duplicate_sources() {
        let saved = Saved {
            order: vec![
                "zed".into(),
                "unknown".into(),
                "zed".into(),
                "openai".into(),
            ],
            ..Saved::default()
        };
        let ordered = saved.ordered();
        assert_eq!(ordered.len(), PROVIDERS.len());
        assert_eq!(PROVIDERS[ordered[0]].id, "zed");
        assert_eq!(PROVIDERS[ordered[1]].id, "openai");
    }

    #[test]
    fn scheduled_refresh_only_starts_on_the_visible_status_page() {
        let profile = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut status = Status::open(profile.path(), true);
        let (request, desired) = watch::channel(None);
        let (sender, reports) = mpsc::channel();
        status.worker = Some(Worker { request, reports });
        status.save(Saved {
            enabled: true,
            refresh: Refresh::OneMinute,
            ..Saved::default()
        });
        status.previous = Some(Instant::now());
        status.update(&ctx, true);
        assert!(desired.borrow().is_none());
        status.previous = Some(Instant::now() - Duration::from_secs(61));
        status.update(&ctx, false);
        assert!(desired.borrow().is_none());
        status.update(&ctx, true);
        let request = desired.borrow().clone().unwrap();
        sender
            .send(Report {
                revision: request.revision,
                checked: chrono::Utc::now(),
                readings: Default::default(),
            })
            .unwrap();
        status.update(&ctx, true);
        assert!(status.pending.is_none());
        assert_eq!(
            desired.borrow().as_ref().unwrap().revision,
            request.revision
        );
    }

    #[test]
    fn second_instance_cannot_restore_disabled_status_from_old_settings() {
        let profile = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut primary = Status::open(profile.path(), true);
        primary.save(Saved {
            enabled: true,
            ..Saved::default()
        });
        let mut second = Status::open(profile.path(), true);
        let mut stale = second.saved.clone();
        stale.order.push("cursor".into());

        primary.save(Saved::default());
        second.save(stale.clone());
        second.update(&ctx, true);
        assert!(!second.active);
        assert!(second.worker.is_none());
        assert!(!Status::open(profile.path(), true).saved.enabled);

        drop(primary);
        second.save(stale);
        assert!(!second.saved.enabled);
        assert!(second.saved.order.is_empty());
    }
}
