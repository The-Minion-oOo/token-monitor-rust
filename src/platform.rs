//! What reading usage needs from the system: child processes that end with the app, the identity
//! of files, the folders of the user and the processes that run.

#[cfg(any(unix, test))]
#[cfg_attr(windows, allow(dead_code))]
mod listing;
#[cfg_attr(windows, path = "platform/windows.rs")]
#[cfg_attr(unix, path = "platform/unix.rs")]
mod system;

pub(crate) use system::*;

/// Reads a start that Claude Code wrote down, as milliseconds since 1970. On Windows its newer
/// versions write the file time of the process, in steps of 100 ns since 1601.
#[cfg(not(target_os = "linux"))]
pub(crate) fn recorded_start(value: &str) -> Option<i64> {
    const TO_1970_MS: i64 = 11_644_473_600_000;
    if cfg!(windows)
        && let Ok(steps) = value.parse::<i64>()
    {
        return (steps > 0).then(|| steps / 10_000 - TO_1970_MS);
    }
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
    use std::path::{Path, PathBuf};
    use std::process::Command;

    /// A start as Claude Code writes it down.
    pub(crate) fn written_start(start: i64) -> String {
        if cfg!(target_os = "linux") {
            return start.to_string();
        }
        let time = chrono::DateTime::from_timestamp_millis(start).unwrap();
        time.format("%a %d %b %Y %H:%M:%S").to_string()
    }

    /// Writes a stand-in for a program, as a command file or a shell script. `%~dp0` in the first
    /// is `$here/` in the other.
    pub(crate) fn stand_in(path: &Path, command_file: &str, script: &str) {
        if cfg!(windows) {
            std::fs::write(path, format!("@echo off\r\n{command_file}\r\n")).unwrap();
            return;
        }
        // Another process writes it. A test that starts a program at the same time would
        // otherwise keep the file open for writing, and then it can't run.
        let lines = r#"printf '#!/bin/sh\nhere=$(/usr/bin/dirname "$0")\n%s\n' "$1" > "$0.new" &&
            chmod +x "$0.new" && mv -f "$0.new" "$0""#;
        let written = Command::new("sh")
            .args(["-c", lines])
            .arg(path)
            .arg(script)
            .status();
        assert!(written.unwrap().success());
    }

    /// A stand-in for the scanner, as a command file or a shell script.
    pub(crate) fn scanner(root: &Path, command_file: &str, script: &str) -> PathBuf {
        if cfg!(windows) {
            let path = root.join("scanner.cmd");
            std::fs::write(&path, format!("{command_file}\r\n")).unwrap();
            return path;
        }
        let path = root.join("scanner.sh");
        // Another process writes it. A test that starts a program at the same time would
        // otherwise keep the file open for writing, and then it can't run.
        let written = Command::new("sh")
            .args([
                "-c",
                r#"printf '#!/bin/sh\n%s\n' "$1" > "$0" && chmod +x "$0""#,
            ])
            .arg(&path)
            .arg(script)
            .status();
        assert!(written.unwrap().success());
        path
    }

    /// Runs `test` in a process of its own. Its environment names only a generated folder, so
    /// it reads nothing of the person who runs the tests.
    pub(crate) fn isolated(name: &str, test: impl FnOnce(&Path)) {
        const ROOT: &str = "TOKEN_MONITOR_ISOLATED_TEST";
        if let Some(root) = std::env::var_os(ROOT) {
            return test(Path::new(&root));
        }
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", name, "--nocapture"])
            .current_dir(&home)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env(ROOT, root.path());
        if let Some(system) = std::env::var_os("SystemRoot").map(PathBuf::from) {
            command
                .env("SystemRoot", &system)
                .env("ComSpec", system.join("System32/cmd.exe"))
                .env("PATH", system.join("System32"));
        }
        for name in ["TEMP", "TMP", "TMPDIR"] {
            command.env(name, root.path());
        }
        for name in ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA"] {
            command.env(name, &home);
        }
        assert!(command.status().unwrap().success());
    }

    /// Makes a second path to a folder.
    pub(crate) fn link_folder(folder: &Path, link: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(folder, link).unwrap();
        #[cfg(windows)]
        {
            let made = Command::new("cmd")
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
        allow(path, 0o000, 0o600)
    }

    #[cfg(unix)]
    fn allow(path: &Path, now: u32, later: u32) -> impl Drop + use<> {
        use std::fs::{Permissions, set_permissions};
        use std::os::unix::fs::PermissionsExt;
        struct Allowed(PathBuf, u32);
        impl Drop for Allowed {
            fn drop(&mut self) {
                set_permissions(&self.0, Permissions::from_mode(self.1)).unwrap();
            }
        }
        set_permissions(path, Permissions::from_mode(now)).unwrap();
        Allowed(path.to_owned(), later)
    }

    /// Keeps a file readable that nothing can replace or remove, until the result is dropped.
    #[cfg(windows)]
    pub(crate) fn fixed(path: &Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        let mut options = std::fs::File::options();
        let options = options.read(true).share_mode(FILE_SHARE_READ);
        options.open(path).unwrap()
    }

    #[cfg(unix)]
    pub(crate) fn fixed(path: &Path) -> impl Drop + use<> {
        allow(path.parent().unwrap(), 0o500, 0o700)
    }
}
