#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
fn main() -> eframe::Result {
    token_monitor_rust::run_desktop()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The desktop preview runs on Windows. Use token-monitor-hub for the standalone Hub.");
}
