//! Where macOS has the files of the app, and how its windows start there.

use super::scanner;
use eframe::egui::ViewportBuilder;
use std::path::{Path, PathBuf};
use std::{env, io};

/// The folder with everything that the app keeps.
pub(in crate::windows) fn app_data(home: &Path) -> io::Result<PathBuf> {
    Ok(home.join("Library/Application Support/Token Monitor Rust"))
}

/// The scanner inside the app bundle, or an installed one.
pub(in crate::windows) fn bundled_scanner(_home: &Path) -> io::Result<PathBuf> {
    let program = env::current_exe()?;
    let contents = program.parent().and_then(Path::parent);
    let bundled = contents.map(|contents| contents.join("Resources/tokscale"));
    match bundled.filter(|file| file.is_file()) {
        Some(bundled) => Ok(bundled),
        None => scanner("tokscale".into()),
    }
}

/// The bundle has the icon of the app.
pub(in crate::windows) fn window(window: ViewportBuilder) -> ViewportBuilder {
    window
}

pub(in crate::windows) fn event_loop() -> Option<eframe::EventLoopBuilderHook> {
    None
}
