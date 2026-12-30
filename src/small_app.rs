//! The settings of the smaller app that Linux and macOS had first.

use crate::profile_json;
use serde_json::{Map, Value};
use std::fs;
use std::path::Path;

/// Files that both apps read in the same way.
const SAME: &[&str] = &[
    "billing.json",
    "desktop-language.json",
    "discord-presence.json",
    "imported-usage.json",
    "plugins.json",
    "provider-status.json",
];
/// Where the smaller app kept its look.
const LOOK: &str = if cfg!(target_os = "macos") {
    "appearance.json"
} else {
    "settings.json"
};

/// Takes over what the smaller app kept beside the folder with the `settings` of this one. Its
/// files stay, and nothing that this app saved is replaced.
pub(crate) fn take_over(settings: &Path) {
    let Some(earlier) = settings.parent().filter(|_| settings.ends_with("usage")) else {
        return;
    };
    for name in SAME {
        let (from, to) = (earlier.join(name), settings.join(name));
        if from.is_file() && !to.exists() {
            let _ = fs::read(&from)
                .and_then(|bytes| profile_json::write_bytes(&to, bytes, 16 * 1024 * 1024));
        }
    }
    let Ok(mut look) = profile_json::read::<Map<String, Value>>(&earlier.join(LOOK)) else {
        return;
    };
    let notch = settings.join("notch-panel.json");
    if let Some(mode) = look.remove("notch").filter(|_| !notch.exists()) {
        let _ = profile_json::write(&notch, &mode);
    }
    look.retain(|name, _| ["theme", "zoom"].contains(&name.as_str()));
    let appearance = settings.join("appearance.json");
    if !look.is_empty() && !appearance.exists() {
        let _ = profile_json::write(&appearance, &look);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_earlier_settings_come_along_once() {
        let root = tempfile::tempdir().unwrap();
        let settings = root.path().join("usage");
        fs::create_dir(&settings).unwrap();
        take_over(&settings);
        assert_eq!(fs::read_dir(&settings).unwrap().count(), 0);

        let saved = r#"{"theme":"light","zoom":120,"notch":"pill","hub":"http://hub.test"}"#;
        fs::write(root.path().join(LOOK), saved).unwrap();
        fs::write(root.path().join("plugins.json"), "earlier").unwrap();
        take_over(&settings);
        let look: Value = profile_json::read(&settings.join("appearance.json")).unwrap();
        assert_eq!(look, serde_json::json!({"theme": "light", "zoom": 120}));
        let notch: Value = profile_json::read(&settings.join("notch-panel.json")).unwrap();
        assert_eq!(notch, "pill");

        let plugins = settings.join("plugins.json");
        assert_eq!(fs::read_to_string(&plugins).unwrap(), "earlier");
        fs::write(&plugins, "changed").unwrap();
        take_over(&settings);
        assert_eq!(fs::read_to_string(&plugins).unwrap(), "changed");
    }
}
