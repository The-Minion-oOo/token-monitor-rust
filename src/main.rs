#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(any(windows, target_os = "macos"))]
fn main() -> eframe::Result {
    token_monitor_rust::run_desktop()
}

#[cfg(not(any(windows, target_os = "macos")))]
fn main() {
    eprintln!(
        "Desktop builds are available for Windows and macOS. Use token-monitor-hub for the standalone Hub."
    );
}
