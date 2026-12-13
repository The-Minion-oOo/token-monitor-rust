#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod android_sync;
#[cfg(windows)]
mod collection;
#[cfg(windows)]
mod dpapi;
#[cfg(windows)]
mod history;
#[cfg(windows)]
mod hub;
#[cfg(windows)]
mod hub_client;
#[cfg(windows)]
mod hub_stream;
#[cfg(windows)]
mod hub_wire;
#[cfg(windows)]
mod live_rate;
#[cfg(windows)]
mod projects;
#[cfg(windows)]
mod session_history;
#[cfg(windows)]
mod transcripts;
#[cfg(windows)]
mod tray_quota;
#[cfg(windows)]
mod usage;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
fn main() -> eframe::Result {
    windows::run()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("This prototype runs on Windows.");
}
