//! What reading usage needs from the system: child processes that end with the app, the identity
//! of files, the folders of the user and the processes that run.

#[cfg(any(unix, test))]
#[cfg_attr(windows, allow(dead_code))]
mod listing;
#[cfg_attr(windows, path = "platform/windows.rs")]
#[cfg_attr(unix, path = "platform/unix.rs")]
mod system;

pub(crate) use system::*;

/// Reads a start that Claude Code wrote down, as milliseconds since 1970.
#[cfg(not(target_os = "linux"))]
pub(crate) fn recorded_start(value: &str) -> Option<i64> {
    ["%a %d %b %Y %H:%M:%S", "%a %b %e %H:%M:%S %Y"]
        .into_iter()
        .find_map(|format| chrono::NaiveDateTime::parse_from_str(value, format).ok())
        .map(|time| time.and_utc().timestamp_millis())
}
