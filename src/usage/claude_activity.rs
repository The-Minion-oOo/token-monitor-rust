use chrono::NaiveDateTime;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Component, Path, Prefix};
use std::time::Duration;
use windows_sys::Win32::Foundation::{FILETIME, WAIT_TIMEOUT};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, GetDriveTypeW, SYNCHRONIZE,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, WaitForSingleObject,
};

use crate::session_activity::State;

const RECORD_BYTES: u64 = 64 * 1024;
const RECORD_LIMIT: usize = 256;
const DIRECTORY_LIMIT: usize = 4 * RECORD_LIMIT;
pub(super) const POLL_INTERVAL: Duration = Duration::from_secs(10);
const LEASE_MS: i64 = 30_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Lease {
    pub(super) state: State,
    observed_ms: i64,
}

impl Lease {
    pub(super) fn new(state: State, observed_ms: i64) -> Self {
        Self { state, observed_ms }
    }

    pub(super) fn expires_after(self, now_ms: i64) -> Option<Duration> {
        let age = now_ms.saturating_sub(self.observed_ms);
        (0..LEASE_MS)
            .contains(&age)
            .then(|| Duration::from_millis((LEASE_MS - age) as u64))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    pid: u32,
    session_id: String,
    pid_domain: String,
    proc_start: String,
    status: Option<String>,
    tempo: Option<String>,
    entrypoint: Option<String>,
    cwd: Option<String>,
}

pub(super) struct Registry {
    pub(super) leases: BTreeMap<String, Lease>,
    pub(super) complete: bool,
}

impl Record {
    fn state(&self) -> Option<State> {
        if matches!(
            self.entrypoint.as_deref(),
            Some("claude-desktop" | "claude-desktop-3p")
        ) {
            return None;
        }
        match (self.tempo.as_deref(), self.status.as_deref()) {
            (Some("blocked"), _) | (_, Some("waiting")) => Some(State::Waiting),
            (Some("active"), _) | (_, Some("busy")) => Some(State::Running),
            (Some("idle"), _) | (_, Some("idle")) => Some(State::Idle),
            _ => None,
        }
    }
}

fn read_record(path: &Path) -> Option<Record> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let info = file.metadata().ok()?;
    if !info.is_file()
        || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || info.len() > RECORD_BYTES
    {
        return None;
    }
    let mut bytes = Vec::with_capacity(info.len() as usize);
    file.take(RECORD_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > RECORD_BYTES {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

pub(super) fn process_start_ms(pid: u32) -> Option<i64> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    }; 4];
    let raw = handle.as_raw_handle();
    if unsafe { GetProcessTimes(raw, &mut created, &mut exited, &mut kernel, &mut user) } == 0
        || unsafe { WaitForSingleObject(raw, 0) } != WAIT_TIMEOUT
    {
        return None;
    }
    let ticks = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    i64::try_from(ticks.checked_sub(116_444_736_000_000_000)? / 10_000).ok()
}

fn recorded_start_ms(value: &str) -> Option<i64> {
    ["%a %d %b %Y %H:%M:%S", "%a %b %e %H:%M:%S %Y"]
        .into_iter()
        .find_map(|format| NaiveDateTime::parse_from_str(value, format).ok())
        .map(|time| time.and_utc().timestamp_millis())
}

/// Whether a folder on a drive of this computer exists. `None` when the path leaves the
/// computer, goes through a link or isn't a folder.
pub(crate) fn local_directory(path: &Path) -> Option<bool> {
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    const DRIVE_RAMDISK: u32 = 6;
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return None;
    };
    if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return None;
    }
    let root = [u16::from(letter), b':' as u16, b'\\' as u16, 0];
    if !matches!(
        unsafe { GetDriveTypeW(root.as_ptr()) },
        DRIVE_REMOVABLE | DRIVE_FIXED | DRIVE_RAMDISK
    ) {
        return None;
    }

    let parents: Vec<_> = path.ancestors().filter(|dir| dir.is_absolute()).collect();
    for dir in parents.into_iter().rev() {
        match fs::symlink_metadata(dir) {
            Ok(info)
                if info.is_dir() && info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Some(false),
            _ => return None,
        }
    }
    Some(true)
}

pub(super) fn read(
    claude_home: &Path,
    user_home: &Path,
    observed_ms: i64,
    cancelled: impl Fn() -> bool,
) -> Option<Registry> {
    let directory = claude_home.join("sessions");
    let empty = || Registry {
        leases: BTreeMap::new(),
        complete: true,
    };
    if !local_directory(&directory)? {
        return Some(empty());
    }
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Some(empty()),
        Err(_) => return None,
    };
    let probes = [
        user_home.join("AppData/Local/Token Monitor/claude-probe"),
        std::env::temp_dir().join("token-monitor-claude-probe"),
    ]
    .map(|path| path.to_string_lossy().replace('/', "\\"));
    let mut verified = BTreeMap::<String, (i64, State)>::new();
    let mut records = 0;
    let mut complete = true;
    for (position, entry) in entries.enumerate() {
        if position == DIRECTORY_LIMIT || cancelled() {
            complete = false;
            break;
        }
        let Ok(entry) = entry else {
            complete = false;
            continue;
        };
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|name| name.strip_suffix(".json"))
            .and_then(|pid| pid.parse::<u32>().ok())
            .filter(|pid| (1..=i32::MAX as u32).contains(pid))
        else {
            continue;
        };
        if name != format!("{pid}.json").as_str() {
            continue;
        }
        if records == RECORD_LIMIT {
            complete = false;
            break;
        }
        records += 1;
        let Some(record) = read_record(&entry.path()) else {
            continue;
        };
        if record.pid != pid
            || record.pid_domain != "win32"
            || matches!(record.session_id.as_str(), "" | "." | "..")
            || record.session_id.len() > 256
            || record.session_id.contains(['/', '\\', ':'])
            || record.session_id.chars().any(char::is_control)
            || record.cwd.as_deref().is_some_and(|cwd| {
                let cwd = cwd.replace('/', "\\");
                probes.iter().any(|path| cwd.eq_ignore_ascii_case(path))
            })
        {
            continue;
        }
        let (Some(state), Some(declared)) = (record.state(), recorded_start_ms(&record.proc_start))
        else {
            continue;
        };
        let Some(actual) = process_start_ms(pid) else {
            continue;
        };
        if declared.abs_diff(actual) <= 1_000
            && verified
                .get(&record.session_id)
                .is_none_or(|(start, _)| actual > *start)
        {
            verified.insert(record.session_id, (actual, state));
        }
    }
    Some(Registry {
        leases: verified
            .into_iter()
            .map(|(id, (_, state))| (id, Lease::new(state, observed_ms)))
            .collect(),
        complete,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, Utc};
    use serde_json::json;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    struct TestProcess(Child);

    impl Drop for TestProcess {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn claimed_pid_must_have_the_same_start_time_and_still_be_running() {
        let root = tempfile::tempdir().unwrap();
        let registry = root.path().join("sessions");
        assert!(
            read(
                root.path(),
                root.path(),
                Utc::now().timestamp_millis(),
                || false,
            )
            .is_some_and(|registry| registry.complete && registry.leases.is_empty())
        );
        fs::create_dir(&registry).unwrap();
        let mut child = TestProcess(
            Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "Start-Sleep -Seconds 20",
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .unwrap(),
        );
        let pid = child.0.id();
        let start = process_start_ms(pid).unwrap();
        let stamp = |timestamp| {
            DateTime::<Utc>::from_timestamp_millis(timestamp)
                .unwrap()
                .format("%a %d %b %Y %H:%M:%S")
                .to_string()
        };
        let path = registry.join(format!("{pid}.json"));
        let write_record = |status: &str, entrypoint: &str, started| {
            let record = json!({
                "pid": pid,
                "pidDomain": "win32",
                "sessionId": "fixture",
                "status": status,
                "entrypoint": entrypoint,
                "procStart": stamp(started)
            });
            fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
        };
        let observed = Utc::now().timestamp_millis();
        let read_fixture = || {
            read(root.path(), root.path(), observed, || false)
                .unwrap()
                .leases
                .get("fixture")
                .copied()
        };
        write_record("waiting", "cli", start);
        assert_eq!(read_fixture(), Some(Lease::new(State::Waiting, observed)));
        fs::write(&path, b"{").unwrap();
        assert_eq!(read_fixture(), None);
        write_record("idle", "cli", start);
        assert_eq!(read_fixture(), Some(Lease::new(State::Idle, observed)));
        write_record("busy", "claude-desktop", start);
        assert_eq!(read_fixture(), None);
        write_record("busy", "cli", start + 2_000);
        assert_eq!(read_fixture(), None);
        write_record("busy", "cli", start);
        child.0.kill().unwrap();
        child.0.wait().unwrap();
        assert_eq!(read_fixture(), None);
    }

    #[test]
    fn a_remote_registry_is_outside_the_windows_process_scope() {
        let path = Path::new(r"\\wsl.localhost\fixture\claude");
        assert!(read(path, path, 1, || false).is_none());
    }

    #[test]
    fn a_registry_beneath_a_junction_is_outside_the_process_scope() {
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("claude");
        fs::create_dir_all(original.join("sessions")).unwrap();
        let alias = temp.path().join("alias");
        let result = Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&alias)
            .arg(&original)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let readings = read(&alias, temp.path(), 1, || false);
        fs::remove_dir(alias).unwrap();
        assert!(readings.is_none());
    }
}
