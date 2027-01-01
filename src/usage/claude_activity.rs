use crate::platform::{
    ROAMING_FOLDER, local_directory, open_ordinary, ordinary, process_domain, process_start,
    recorded_start, roaming_app_data, same_start,
};
use crate::session_activity::State;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::Path;
use std::time::Duration;

const RECORD_BYTES: u64 = 64 * 1024;
const RECORD_LIMIT: usize = 256;
const DIRECTORY_LIMIT: usize = 4 * RECORD_LIMIT;
pub(super) const POLL_INTERVAL: Duration = Duration::from_secs(10);
const LEASE_MS: i64 = 30_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Lease {
    pub(super) state: State,
    pub(super) observed_ms: i64,
}

impl Lease {
    /// The session runs or waits for an answer.
    pub(super) fn active(self, now_ms: i64) -> bool {
        self.state != State::Idle && self.expires_after(now_ms).is_some()
    }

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
    let file = open_ordinary(path).ok()?;
    let info = file.metadata().ok()?;
    if !info.is_file() || !ordinary(&info) || info.len() > RECORD_BYTES {
        return None;
    }
    let mut bytes = Vec::with_capacity(info.len() as usize);
    file.take(RECORD_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > RECORD_BYTES {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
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
    let app_data = if cfg!(windows) {
        user_home.join("AppData/Local")
    } else {
        roaming_app_data().unwrap_or_else(|| user_home.join(ROAMING_FOLDER))
    };
    let probes = [
        app_data.join("Token Monitor/claude-probe"),
        std::env::temp_dir().join("token-monitor-claude-probe"),
    ];
    let own = crate::this_computer::claude_probe();
    let probes = probes.into_iter().chain(own);
    let probes: Vec<_> = probes
        .map(|path| path.to_string_lossy().replace('/', "\\"))
        .collect();
    let domain = process_domain();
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
            || Some(&record.pid_domain) != domain.as_ref()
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
        let (Some(state), Some(declared)) = (record.state(), recorded_start(&record.proc_start))
        else {
            continue;
        };
        let Some(actual) = process_start(pid) else {
            continue;
        };
        if same_start(declared, actual)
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
    use crate::platform::in_background;
    use crate::platform::testing::written_start;
    use chrono::Utc;
    use serde_json::json;
    use std::process::{Child, Command};

    struct TestProcess(Child);

    impl Drop for TestProcess {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_start_is_read_as_text_and_as_a_file_time() {
        let start = 1_798_171_323_326;
        assert_eq!(recorded_start("134426449233263856"), Some(start));
        let text = recorded_start(&written_start(start)).unwrap();
        assert!(same_start(text, start));
        for wrong in ["0", "-5", "", "soon"] {
            assert_eq!(recorded_start(wrong), None, "{wrong}");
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
        let mut command = Command::new(if cfg!(windows) { "ping" } else { "sleep" });
        if cfg!(windows) {
            command.args(["127.0.0.1", "-n"]);
        }
        command.arg("20").stdout(std::process::Stdio::null());
        let mut child = TestProcess(in_background(&mut command).spawn().unwrap());
        let pid = child.0.id();
        let start = process_start(pid).unwrap();
        let path = registry.join(format!("{pid}.json"));
        let write_record = |status: &str, entrypoint: &str, started| {
            let record = json!({
                "pid": pid,
                "pidDomain": process_domain(),
                "sessionId": "fixture",
                "status": status,
                "entrypoint": entrypoint,
                "procStart": written_start(started)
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

    #[cfg(windows)]
    #[test]
    fn a_registry_beneath_a_junction_is_outside_the_process_scope() {
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("claude");
        fs::create_dir_all(original.join("sessions")).unwrap();
        let alias = temp.path().join("alias");
        crate::platform::testing::link_folder(&original, &alias);
        let readings = read(&alias, temp.path(), 1, || false);
        fs::remove_dir(alias).unwrap();
        assert!(readings.is_none());
    }
}
