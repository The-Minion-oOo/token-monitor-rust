//! What a Linux desktop needs besides the app itself: its folders, the AppImage it runs from, the
//! entry for sign-in.

pub(crate) mod appimage;
pub(crate) mod launch;

use std::path::PathBuf;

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
