// macOS and Linux use only a part of this so far. Windows builds still name what nothing uses.

mod agent;
mod calendar;
#[cfg_attr(not(windows), allow(dead_code))]
mod device_kind;
mod hub;
mod hub_build;
mod hub_endpoint;
mod hub_stream;
mod hub_wire;
mod js_json;
mod language;
mod output;
pub mod plugin_package;
mod profile_json;
mod replace_file;
mod scanner_report;
mod standalone;
// The agent only shares the readings, and shows none.
#[cfg_attr(not(desktop), allow(dead_code))]
mod system_monitor;
mod this_computer;
mod this_system;
#[cfg_attr(not(windows), allow(dead_code))]
mod vendors;

#[cfg(desktop)]
mod desktop_import;
#[cfg(desktop)]
mod desktop_locale;

#[cfg(desktop)]
mod desktop_look;
#[cfg(desktop)]
mod desktop_plugins;
#[cfg(desktop)]
mod desktop_status;
#[cfg(desktop)]
mod desktop_ui;
#[cfg(desktop)]
mod discord_presence;
#[cfg(desktop)]
mod edge_geometry;
#[cfg(any(target_os = "macos", test))]
mod icloud_device;
#[cfg(all(desktop, any(target_os = "macos", test)))]
mod icloud_subscriptions;
#[cfg(all(target_os = "linux", feature = "linux-desktop"))]
mod linux;
#[cfg(any(target_os = "macos", test))]
mod notch_geometry;
#[cfg(desktop)]
mod outbound;
#[cfg(desktop)]
mod platform;
#[cfg(any(target_os = "macos", test))]
mod screen_geometry;
#[cfg(any(desktop, test))]
mod session_activity;
#[cfg(all(desktop, not(windows)))]
mod small_app;
#[cfg_attr(
    not(any(
        target_os = "macos",
        all(target_os = "linux", feature = "linux-desktop"),
        test
    )),
    allow(dead_code)
)]
mod source_stamp;

#[cfg_attr(not(desktop), allow(dead_code))]
#[path = "windows/atomic_file.rs"]
mod atomic_file;
#[cfg(desktop)]
mod collection;
#[cfg(windows)]
mod dpapi;
#[cfg(desktop)]
mod history;
#[cfg(desktop)]
mod hub_client;
#[cfg(all(desktop, not(windows)))]
mod keyring;
/// What encrypts a secret before it is saved: Windows itself, or a key from the keyring.
#[cfg(windows)]
use dpapi as secrets;
#[cfg(all(desktop, not(windows)))]
use keyring as secrets;
#[cfg(desktop)]
mod live_rate;
#[cfg(desktop)]
mod projects;
#[cfg(desktop)]
mod recap;
#[cfg(desktop)]
mod session_history;
#[cfg(desktop)]
mod transcripts;
#[cfg(desktop)]
mod tray_quota;
#[cfg(desktop)]
mod usage;
#[cfg(desktop)]
mod windows;

#[cfg(desktop)]
pub fn run_desktop() -> eframe::Result {
    if let Some(result) = desktop_import::command() {
        return result.map_err(|error| eframe::Error::AppCreation(Box::new(error)));
    }
    windows::run()
}

pub use output::warn;

pub fn run_hub() -> std::io::Result<()> {
    output::finish(standalone::run())
}

pub fn run_agent() -> std::io::Result<()> {
    output::finish(agent::run())
}
