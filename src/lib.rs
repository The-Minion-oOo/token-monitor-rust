mod agent;
mod calendar;
mod hub;
mod hub_endpoint;
mod hub_stream;
mod hub_wire;
mod js_json;
mod language;
mod output;
pub mod plugin_package;
mod profile_json;
mod scanner_report;
mod standalone;
mod this_computer;
mod this_system;
#[cfg_attr(not(windows), allow(dead_code))]
mod vendors;

#[cfg(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", feature = "linux-desktop")
))]
mod desktop_import;
#[cfg(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", feature = "linux-desktop")
))]
mod desktop_locale;

#[cfg(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", feature = "linux-desktop")
))]
#[cfg_attr(not(windows), allow(dead_code))]
mod desktop_look;
#[cfg(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", feature = "linux-desktop")
))]
mod desktop_plugins;
#[cfg(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", feature = "linux-desktop")
))]
mod desktop_status;
#[cfg(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", feature = "linux-desktop")
))]
mod desktop_ui;
#[cfg(any(
    target_os = "macos",
    all(target_os = "linux", feature = "linux-desktop")
))]
mod desktop_usage;
#[cfg(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", feature = "linux-desktop")
))]
mod discord_presence;
#[cfg(any(windows, target_os = "macos", test))]
mod edge_geometry;
#[cfg(any(target_os = "macos", test))]
mod icloud_device;
#[cfg(any(target_os = "macos", test))]
mod icloud_subscriptions;
#[cfg(all(target_os = "linux", feature = "linux-desktop"))]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(target_os = "macos", test))]
mod notch_geometry;
#[cfg(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", feature = "linux-desktop")
))]
mod outbound;
#[cfg(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", feature = "linux-desktop")
))]
#[cfg_attr(not(windows), allow(dead_code, unused_imports))]
mod platform;
#[cfg(any(target_os = "macos", test))]
mod screen_geometry;
#[cfg(any(windows, target_os = "macos", test))]
mod session_activity;
#[cfg_attr(
    not(any(
        target_os = "macos",
        all(target_os = "linux", feature = "linux-desktop"),
        test
    )),
    allow(dead_code)
)]
mod source_stamp;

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
mod live_rate;
#[cfg(windows)]
mod projects;
#[cfg(windows)]
mod recap;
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

#[cfg(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", feature = "linux-desktop")
))]
pub fn run_desktop() -> eframe::Result {
    if let Some(result) = desktop_import::command() {
        return result.map_err(|error| eframe::Error::AppCreation(Box::new(error)));
    }
    #[cfg(windows)]
    let result = windows::run();
    #[cfg(target_os = "macos")]
    let result = macos::run();
    #[cfg(target_os = "linux")]
    let result = linux::run();
    result
}

pub use output::warn;

pub fn run_hub() -> std::io::Result<()> {
    output::finish(standalone::run())
}

pub fn run_agent() -> std::io::Result<()> {
    output::finish(agent::run())
}
