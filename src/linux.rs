//! What a Linux desktop needs besides the app itself: its folders, the AppImage it runs from, the
//! entry for sign-in and the settings of the smaller app that came before.

pub(crate) mod appimage;
pub(crate) mod launch;

use crate::profile_json;
use serde_json::{Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

/// The name of the app for the desktop, for example of its windows and its tray icon.
pub(crate) const APP_ID: &str = "token-monitor-rust";

/// The program that a sign-in starts: the AppImage itself, or this file.
pub(crate) fn program() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    match appimage::AppImage::detect(&exe) {
        Some(image) => image.file,
        None => Some(exe),
    }
}

/// The entry that starts the app at sign-in.
pub(crate) fn sign_in_entry() -> Option<launch::Entry> {
    let mut entry = launch::Entry::open(&program()?).ok()?;
    if entry.state == launch::State::EarlierEntry {
        // Another version of this app made it, which starts in another way.
        let _ = entry.set(false).and_then(|()| entry.set(true));
    }
    Some(entry)
}

pub(crate) fn default_profile() -> Option<PathBuf> {
    xdg_home("XDG_STATE_HOME", ".local/state").map(|state| state.join(APP_ID))
}

fn xdg_home(key: &str, fallback: &str) -> Option<PathBuf> {
    let absolute = |key: &str| {
        let path = PathBuf::from(std::env::var_os(key)?);
        path.is_absolute().then_some(path)
    };
    absolute(key).or_else(|| Some(absolute("HOME")?.join(fallback)))
}

/// Takes over what the smaller app kept beside the folder with the `settings` of this one. Its
/// files stay, and nothing that this app saved is replaced.
pub(crate) fn take_over(settings: &Path) {
    const SAME: [&str; 5] = [
        "desktop-language.json",
        "discord-presence.json",
        "imported-usage.json",
        "plugins.json",
        "provider-status.json",
    ];
    let Some(earlier) = settings.parent() else {
        return;
    };
    for name in SAME {
        let (from, to) = (earlier.join(name), settings.join(name));
        if from.is_file() && !to.exists() {
            let _ = fs::read(&from)
                .and_then(|bytes| profile_json::write_bytes(&to, bytes, 16 * 1024 * 1024));
        }
    }
    let appearance = settings.join("appearance.json");
    let earlier = profile_json::read::<Map<String, Value>>(&earlier.join("settings.json"));
    if let Ok(mut look) = earlier
        && !appearance.exists()
    {
        look.retain(|name, _| ["theme", "zoom"].contains(&name.as_str()));
        if !look.is_empty() {
            let _ = profile_json::write(&appearance, &look);
        }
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

        let saved = r#"{"theme":"light","zoom":120,"hub":"http://hub.test"}"#;
        fs::write(root.path().join("settings.json"), saved).unwrap();
        fs::write(root.path().join("plugins.json"), "earlier").unwrap();
        take_over(&settings);
        let look: Value = profile_json::read(&settings.join("appearance.json")).unwrap();
        assert_eq!(look, serde_json::json!({"theme": "light", "zoom": 120}));

        let plugins = settings.join("plugins.json");
        assert_eq!(fs::read_to_string(&plugins).unwrap(), "earlier");
        fs::write(&plugins, "changed").unwrap();
        take_over(&settings);
        assert_eq!(fs::read_to_string(&plugins).unwrap(), "changed");
    }
}
