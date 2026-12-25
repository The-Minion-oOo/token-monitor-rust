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

/// Whether a recorded start is the real one. Only Linux writes it down exactly.
pub(crate) fn same_start(recorded: i64, actual: i64) -> bool {
    let tolerance = if cfg!(target_os = "linux") { 0 } else { 1_000 };
    recorded.abs_diff(actual) <= tolerance
}

/// Helpers for the tests of other modules.
#[cfg(test)]
pub(crate) mod testing {
    use std::path::Path;

    /// A start as Claude Code writes it down.
    pub(crate) fn written_start(start: i64) -> String {
        if cfg!(target_os = "linux") {
            return start.to_string();
        }
        let time = chrono::DateTime::from_timestamp_millis(start).unwrap();
        time.format("%a %d %b %Y %H:%M:%S").to_string()
    }

    /// Makes a second path to a folder.
    pub(crate) fn link_folder(folder: &Path, link: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(folder, link).unwrap();
        #[cfg(windows)]
        {
            let made = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .args([link, folder])
                .output()
                .unwrap();
            assert!(made.status.success(), "{made:?}");
        }
    }

    /// Nobody can read the file until this is dropped.
    #[cfg(windows)]
    pub(crate) fn shut(path: &Path) -> impl Drop + use<> {
        use std::os::windows::fs::OpenOptionsExt;
        struct Shut(#[allow(dead_code)] std::fs::File);
        impl Drop for Shut {
            fn drop(&mut self) {}
        }
        let mut options = std::fs::File::options();
        Shut(options.read(true).share_mode(0).open(path).unwrap())
    }

    /// Nobody can read the file until this is dropped.
    #[cfg(unix)]
    pub(crate) fn shut(path: &Path) -> impl Drop + use<> {
        use std::fs::{Permissions, set_permissions};
        use std::os::unix::fs::PermissionsExt;
        struct Shut(std::path::PathBuf);
        impl Drop for Shut {
            fn drop(&mut self) {
                set_permissions(&self.0, Permissions::from_mode(0o600)).unwrap();
            }
        }
        set_permissions(path, Permissions::from_mode(0o000)).unwrap();
        Shut(path.to_owned())
    }
}
