//! Whether the monitor is on, and which Hub may have the totals of this device. Both are off
//! until someone chooses them.

use crate::desktop_locale::phrase;
use crate::desktop_look::rows;
use crate::hub_endpoint::Endpoint;
use crate::windows::profile_json::{self, Stored};
use eframe::egui::Ui;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

const HINT: &str = "Requires a Hub with a secret. Process names stay local.";

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Saved {
    enabled: bool,
    /// The Hub and the device this was allowed for. Another of either has to ask again.
    share_target: Option<String>,
}

pub(in crate::windows) struct Settings(Stored<Saved>);

/// Stands for a Hub and the name of this device on it, without telling either.
pub(in crate::windows) fn target(hub: &Endpoint, device: &str) -> String {
    let text = serde_json::json!([hub.base().as_str(), device]).to_string();
    let hash = Sha256::digest(text);
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl Settings {
    pub(in crate::windows) fn open(root: &Path) -> Self {
        let path = root.join("system-monitor.json");
        Self(Stored::open(path, profile_json::read))
    }

    pub(in crate::windows) fn enabled(&self) -> bool {
        self.0.value.enabled
    }

    pub(in crate::windows) fn shares(&self, target: Option<&str>) -> bool {
        let allowed = self.0.value.share_target.as_deref();
        self.enabled() && allowed.is_some() && allowed == target
    }

    fn save(&mut self, change: impl FnOnce(&mut Saved)) -> bool {
        let mut next = self.0.value.clone();
        change(&mut next);
        next != self.0.value && self.0.save(next, profile_json::read)
    }

    /// The switch among the general settings.
    pub(in crate::windows) fn general_ui(&mut self, ui: &mut Ui) {
        rows::card(ui, "Experimental features", |ui| {
            let mut enabled = self.enabled();
            if rows::switch_row(ui, "System monitor", &mut enabled) {
                self.save(|saved| {
                    // Turning it on again doesn't share again.
                    (saved.enabled, saved.share_target) = (enabled, None);
                });
            }
            rows::note(
                ui,
                "Show CPU, memory, GPU, disk and network activity. Hub sharing is optional.",
            );
            self.message_ui(ui);
        });
    }

    /// The switch beside what else goes to a Hub.
    pub(in crate::windows) fn share_ui(&mut self, ui: &mut Ui, target: Option<&str>) {
        if !self.enabled() {
            return;
        }
        let shares = self.shares(target);
        let mut next = shares;
        ui.add_enabled_ui(target.is_some(), |ui| {
            rows::switch_row(ui, "Share totals with Hub", &mut next);
        });
        rows::note(ui, HINT);
        if next != shares {
            let target = target.filter(|_| next).map(str::to_owned);
            self.save(|saved| saved.share_target = target);
        }
        // What was allowed for another Hub can be taken back while that isn't there.
        if self.0.value.share_target.is_some()
            && !self.shares(target)
            && ui
                .button(phrase(ui, "Revoke saved sharing approval"))
                .clicked()
        {
            self.save(|saved| saved.share_target = None);
        }
        self.message_ui(ui);
    }

    fn message_ui(&self, ui: &mut Ui) {
        if let Some(message) = self.0.message {
            rows::note(ui, message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sharing_is_allowed_for_one_hub_and_one_name() {
        let folder = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(folder.path());
        let hub = |address: &str| Endpoint::new(address, "secret").ok().unwrap();
        let first = target(&hub("https://hub.example"), "laptop");
        assert_eq!(first.len(), 64);
        assert_ne!(first, target(&hub("https://hub.example"), "tower"));
        // The address in use doesn't change what was allowed.
        let one = hub("http://192.168.1.23:17321");
        let allowed = target(&one, "laptop");
        let both = one.with_second("http://100.64.0.1:17321").unwrap();
        for index in [None, Some(0), Some(1)] {
            both.choose(index);
            assert_eq!(target(&both, "laptop"), allowed);
        }
        assert_ne!(first, target(&hub("https://other.example"), "laptop"));
        assert!(!settings.enabled() && !settings.shares(Some(&first)));
        settings.save(|saved| saved.enabled = true);
        assert!(!settings.shares(Some(&first)) && !settings.shares(None));
        settings.save(|saved| saved.share_target = Some(first.clone()));
        let settings = Settings::open(folder.path());
        assert!(settings.enabled() && settings.shares(Some(&first)));
        assert!(!settings.shares(Some("another")) && !settings.shares(None));
    }
}
