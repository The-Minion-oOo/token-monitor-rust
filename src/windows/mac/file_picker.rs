//! Asks for a file or a folder in the dialog of macOS.

use super::native::HWND;
use objc2_app_kit::{NSModalResponseOK, NSOpenPanel, NSSavePanel};
use objc2_foundation::{NSArray, NSString};
use std::path::PathBuf;

pub(crate) fn choose(
    _owner: HWND,
    title: &str,
    filter_name: &str,
    pattern: &str,
) -> Option<PathBuf> {
    open(title, filter_name, pattern)
}

pub(crate) fn open(title: &str, _filter_name: &str, pattern: &str) -> Option<PathBuf> {
    dispatch2::run_on_main(|mtm| {
        let panel = NSOpenPanel::openPanel(mtm);
        panel.setAllowsMultipleSelection(false);
        only(&panel, pattern);
        ask(&panel, title)
    })
}

/// Asks where to save a file. `kind` is the name, the pattern and the extension of such files.
pub(crate) fn save(title: &str, name: &str, kind: [&str; 3]) -> Option<PathBuf> {
    dispatch2::run_on_main(|mtm| {
        let panel = NSSavePanel::savePanel(mtm);
        panel.setNameFieldStringValue(&NSString::from_str(name));
        only(&panel, kind[1]);
        ask(&panel, title)
    })
}

/// Asks for a folder.
pub(crate) fn folder(_owner: HWND, title: &str) -> Result<Option<PathBuf>, &'static str> {
    Ok(dispatch2::run_on_main(|mtm| {
        let panel = NSOpenPanel::openPanel(mtm);
        panel.setAllowsMultipleSelection(false);
        panel.setCanChooseFiles(false);
        panel.setCanChooseDirectories(true);
        panel.setCanCreateDirectories(true);
        ask(&panel, title)
    }))
}

/// Offers only files with the extensions of a pattern such as `*.png;*.svg`.
fn only(panel: &NSSavePanel, pattern: &str) {
    let extensions: Vec<_> = pattern
        .split(';')
        .filter_map(|part| part.strip_prefix("*."))
        .filter(|extension| *extension != "*")
        .map(NSString::from_str)
        .collect();
    if !extensions.is_empty() {
        // The newer types know no extension that only this app uses.
        #[allow(deprecated)]
        panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&extensions)));
    }
}

/// These dialogs have no title of their own, so the message says what is wanted.
fn ask(panel: &NSSavePanel, title: &str) -> Option<PathBuf> {
    panel.setMessage(Some(&NSString::from_str(title)));
    if panel.runModal() != NSModalResponseOK {
        return None;
    }
    let path = PathBuf::from(panel.URL()?.path()?.to_string());
    path.is_absolute().then_some(path)
}
