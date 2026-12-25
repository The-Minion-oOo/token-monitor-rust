#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(desktop)]
fn main() -> eframe::Result {
    token_monitor_rust::run_desktop()
}

#[cfg(not(desktop))]
fn main() {
    eprintln!(
        "Desktop builds are available for Windows and macOS. On Linux, build with --features linux-desktop. Use token-monitor-hub for the standalone Hub."
    );
}
