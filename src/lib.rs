mod calendar;
mod hub;
mod hub_stream;
mod profile_json;
mod standalone;

#[cfg(windows)]
mod android_sync;
#[cfg(windows)]
#[path = "windows/atomic_file.rs"]
mod atomic_file;
#[cfg(windows)]
mod collection;
#[cfg(windows)]
mod dpapi;
#[cfg(windows)]
mod history;
#[cfg(windows)]
mod hub_client;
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
pub fn run_desktop() -> eframe::Result {
    windows::run()
}

pub fn run_hub() -> std::io::Result<()> {
    standalone::run()
}
