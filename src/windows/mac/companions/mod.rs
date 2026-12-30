//! What only a Mac has beside the app: the panel at the notch, the widgets of macOS and totals
//! that Macs share through iCloud Drive.

mod icloud;
mod notch;
mod panel;
mod usage_totals;
mod widget;

use super::billing::Billing;
use super::native::{HWND, window};
use crate::desktop_locale::phrase;
use crate::desktop_look::rows::{card, choices, note, switch_row};
use crate::notch_geometry::NotchMode;
use crate::profile_json;
use crate::scanner_report::ModelReport;
use eframe::egui::{Context, Ui};
use notch::Notch;
use objc2::MainThreadMarker;
use objc2_app_kit::NSScreen;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Today, This Month and All Time.
pub(super) type Reports = [ModelReport; 3];

/// A command of a check with generated data.
#[derive(Clone, Copy, Debug)]
pub(super) enum Command {
    Notch(NotchMode),
    Hover(bool),
    Click,
    Press,
    Widgets(bool),
    ICloudFixture,
    ICloud(bool),
    ICloudRefresh,
}

impl Command {
    pub(super) fn parse(line: &str) -> Option<Self> {
        Some(match line {
            "notch-off" => Self::Notch(NotchMode::Off),
            "notch-auto" => Self::Notch(NotchMode::Auto),
            "notch-pill" => Self::Notch(NotchMode::Pill),
            "notch-enter" => Self::Hover(true),
            "notch-leave" => Self::Hover(false),
            "notch-click" => Self::Click,
            "notch-press" => Self::Press,
            "widgets-on" => Self::Widgets(true),
            "widgets-off" => Self::Widgets(false),
            "icloud-fixture" => Self::ICloudFixture,
            "icloud-on" => Self::ICloud(true),
            "icloud-off" => Self::ICloud(false),
            "icloud-refresh" => Self::ICloudRefresh,
            _ => return None,
        })
    }
}

pub(super) struct Companions {
    notch: Notch,
    mode: NotchMode,
    mode_path: PathBuf,
    mode_failed: bool,
    widgets: Option<widget::Publisher>,
    icloud: Option<icloud::Sync>,
    /// What the widgets and the other Macs were told last.
    told: Option<Reports>,
    failed: bool,
}

impl Companions {
    /// `isolated` is a profile of its own, which stays away from the widgets and the folder of
    /// this person.
    pub(super) fn open(
        settings: &Path,
        codex_home: PathBuf,
        benchmark: bool,
        isolated: bool,
        ctx: &Context,
    ) -> Self {
        let profile = crate::this_computer::shared(settings);
        let fixture = benchmark && isolated;
        let mode_path = settings.join("notch-panel.json");
        Self {
            notch: Notch::new(codex_home),
            mode: profile_json::read(&mode_path).unwrap_or_default(),
            mode_path,
            mode_failed: false,
            widgets: widget::Publisher::open(&profile, fixture, !isolated, ctx),
            icloud: icloud::Sync::open(&profile, fixture, !isolated, ctx),
            told: None,
            failed: false,
        }
    }

    /// `reports` are the current ones, or nothing while they can't be trusted.
    pub(super) fn take(&mut self, reports: Option<Reports>) {
        let failed = reports.is_none();
        if self.failed == failed && (failed || self.told == reports) {
            return;
        }
        self.failed = failed;
        self.told = reports.or(self.told.take());
        let fresh = self.told.as_ref().filter(|_| !failed);
        if let Some(widgets) = &self.widgets {
            match fresh {
                Some(reports) => widgets.record(reports),
                None => widgets.stale(),
            }
        }
        if let Some(icloud) = &self.icloud {
            icloud.record(fresh);
        }
    }

    pub(super) fn update(&mut self, ctx: &Context, own: HWND) {
        if let Some(icloud) = &mut self.icloud {
            icloud.poll();
        }
        let today = self.told.as_ref().filter(|_| !self.failed);
        let today = today.map(|[today, ..]| today.total_tokens());
        let screen = window(own).and_then(|window| window.screen());
        let screen = screen.or_else(|| MainThreadMarker::new().and_then(NSScreen::mainScreen));
        self.notch.update(ctx, screen.as_deref(), self.mode, today);
    }

    fn set_mode(&mut self, mode: NotchMode) {
        self.mode_failed = profile_json::write(&self.mode_path, &mode).is_err();
        if !self.mode_failed {
            self.mode = mode;
        }
    }

    fn share_widgets(&mut self, enable: bool) {
        if let Some(widgets) = &mut self.widgets
            && widgets.set_sharing(enable)
            && enable
            && !self.failed
            && let Some(reports) = &self.told
        {
            widgets.record(reports);
        }
    }

    pub(super) fn run(&mut self, command: Command) {
        match command {
            Command::Notch(mode) => self.set_mode(mode),
            Command::Hover(inside) => self.notch.benchmark_hover(inside),
            Command::Click => self.notch.benchmark_click(),
            Command::Press => self.notch.benchmark_press(),
            Command::Widgets(enable) => self.share_widgets(enable),
            Command::ICloudFixture => {
                if let Some(icloud) = &mut self.icloud {
                    icloud.choose_fixture();
                }
            }
            Command::ICloud(enable) => {
                let reports = self.told.clone().filter(|_| !self.failed);
                if let Some(icloud) = &mut self.icloud {
                    icloud.set_enabled(enable, reports.as_ref());
                }
            }
            Command::ICloudRefresh => {
                if let Some(icloud) = &self.icloud {
                    icloud.refresh();
                }
            }
        }
    }

    /// The notch panel and the widgets, below the other places that show the app.
    pub(super) fn display_ui(&mut self, ui: &mut Ui) {
        card(ui, phrase(ui, "Notch Panel"), |ui| {
            let mut on = self.mode != NotchMode::Off;
            let before = self.mode;
            let mut mode = self.mode;
            if switch_row(ui, "Show the Notch Panel", &mut on) {
                mode = if on { NotchMode::Auto } else { NotchMode::Off };
            }
            note(
                ui,
                "Shows at the top of the screen while Codex works. Click to open.",
            );
            if on && before != NotchMode::Off {
                let shapes = [
                    (NotchMode::Auto, "Auto"),
                    (NotchMode::Notch, "Notch"),
                    (NotchMode::Pill, "Pill"),
                ];
                choices(ui, "Entry shape", &mut mode, &shapes);
            }
            if mode != before {
                self.set_mode(mode);
            }
            if self.mode_failed {
                note(ui, "Could not save this setting.");
            }
        });
        let Some(widgets) = &self.widgets else {
            return;
        };
        let (mut sharing, failed) = (widgets.sharing(), widgets.failed());
        card(ui, phrase(ui, "Widgets"), |ui| {
            if switch_row(ui, "Share usage with the widgets", &mut sharing) {
                self.share_widgets(sharing);
            }
            note(
                ui,
                "Lets the widgets of this app show today, this month and all time.",
            );
            if failed {
                note(ui, "Could not update the widgets.");
            }
        });
    }

    pub(super) fn icloud_ui(&mut self, ui: &mut Ui) {
        let reports = self.told.clone().filter(|_| !self.failed);
        if let Some(icloud) = &mut self.icloud {
            card(ui, phrase(ui, "iCloud Drive"), |ui| {
                icloud.settings(ui, reports.as_ref());
            });
        }
    }

    /// Keeps the subscriptions in step with the other Macs. Returns whether that is on.
    pub(super) fn sync_subscriptions(&self, billing: &mut Billing, ctx: &Context) -> bool {
        let Some(icloud) = &self.icloud else {
            return false;
        };
        let Some((link, lost)) = icloud.subscriptions() else {
            return false;
        };
        billing.agree(&link.hub);
        if !lost.is_empty() && billing.keep_lost(&link.hub, &lost) {
            icloud.kept(lost);
        }
        billing.sync(Some(link), ctx, |exchange| icloud.exchange(exchange));
        true
    }

    /// What a check reads.
    pub(super) fn evidence(&self) -> Value {
        json!({
            "notch_mode": self.mode,
            "notch": self.notch.status(),
            "widgets_available": self.widgets.is_some(),
            "widget_sharing": self.widgets.as_ref().is_some_and(widget::Publisher::sharing),
            "widget_error": self.widgets.as_ref().is_some_and(widget::Publisher::failed),
            "icloud": self.icloud.as_ref().map(icloud::Sync::evidence),
        })
    }
}
