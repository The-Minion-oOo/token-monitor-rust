//! Lets a Hub count this computer once, although the app and the agent can both send its usage.
//!
//! They read the same logs. So they share one device ID, which makes one's usage replace the
//! other's, and only one of them sends at a time.

use crate::profile_json;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use uuid::Uuid;

const FILE: &str = "hub-device.json";
const LOCK: &str = "hub-usage.lock";

#[derive(Default, Deserialize, Serialize)]
struct Device {
    id: Option<Uuid>,
}

/// The app's folder for this user. The agent uses it too, whatever its own state directory is.
pub(crate) fn folder() -> Option<PathBuf> {
    let absolute = |name: &str| {
        let path = PathBuf::from(std::env::var_os(name)?);
        path.is_absolute().then_some(path)
    };
    if cfg!(windows) {
        let local = absolute("LOCALAPPDATA")
            .or_else(|| Some(absolute("USERPROFILE")?.join(r"AppData\Local")))?;
        Some(local.join(r"TokenMonitorRust\usage"))
    } else if cfg!(target_os = "macos") {
        Some(absolute("HOME")?.join("Library/Application Support/Token Monitor Rust"))
    } else {
        let state =
            absolute("XDG_STATE_HOME").or_else(|| Some(absolute("HOME")?.join(".local/state")))?;
        Some(state.join("token-monitor-rust"))
    }
}

/// Whether the agent can have made this file in the app's folder.
#[cfg(windows)]
pub(crate) fn is_shared_file(name: &str) -> bool {
    [FILE, LOCK].contains(&name)
}

/// Takes the right to send this computer's usage. The error is `WouldBlock` while another program
/// has it. It is free again when that program ends, also after a crash.
pub(crate) fn claim(folder: &Path) -> io::Result<File> {
    profile_json::lock_directory(folder, LOCK)
}

/// The device ID of this computer, if a program has chosen it already.
pub(crate) fn device(folder: &Path) -> Option<Uuid> {
    profile_json::read::<Device>(&folder.join(FILE)).ok()?.id
}

pub(crate) fn set_device(folder: &Path, id: Uuid) -> io::Result<()> {
    if device(folder) == Some(id) {
        return Ok(());
    }
    std::fs::create_dir_all(folder)?;
    profile_json::write(&folder.join(FILE), &Device { id: Some(id) })
}

/// The app's side. The app opens either way, and only leaves its usage out while an agent sends it.
#[cfg(windows)]
pub(crate) struct Sender {
    folder: PathBuf,
    lock: Option<File>,
    sends: bool,
    /// When another program was last seen to have the right.
    busy: Option<std::time::Instant>,
}

#[cfg(windows)]
impl Sender {
    pub const RETRY: std::time::Duration = std::time::Duration::from_secs(15);

    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            lock: None,
            sends: false,
            busy: None,
        }
    }

    /// Whether the app sends this computer's usage.
    pub fn sends(&self) -> bool {
        self.sends
    }

    /// Whether another program sends it instead.
    pub fn elsewhere(&self) -> bool {
        self.busy.is_some()
    }

    /// Asks for the right to send, or gives it back. Returns whether the app has just got it.
    pub fn follow(&mut self, wants: bool) -> bool {
        if !wants {
            (self.lock, self.sends, self.busy) = (None, false, None);
        }
        if !wants || self.sends || self.busy.is_some_and(|at| at.elapsed() < Self::RETRY) {
            return false;
        }
        self.busy = None;
        match claim(&self.folder) {
            Ok(lock) => self.lock = Some(lock),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                self.busy = Some(std::time::Instant::now());
            }
            // Without the folder nothing can be agreed, and the app sends as it always did.
            Err(_) => (),
        }
        self.sends = self.busy.is_none();
        self.sends
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_program_at_a_time_sends_under_one_id() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("usage");
        assert_eq!(device(&folder), None);
        let id = Uuid::new_v4();
        set_device(&folder, id).unwrap();
        assert_eq!(device(&folder), Some(id));

        let agent = claim(&folder).unwrap();
        let second = claim(&folder).unwrap_err();
        assert_eq!(second.kind(), io::ErrorKind::WouldBlock);
        #[cfg(windows)]
        {
            let mut app = Sender::new(folder.clone());
            assert!(!app.follow(false) && !app.elsewhere());
            assert!(!app.follow(true) && app.elsewhere() && !app.sends());
            drop(agent);
            app.busy = std::time::Instant::now().checked_sub(Sender::RETRY);
            assert!(app.follow(true) && !app.elsewhere() && app.sends());
            assert!(!app.follow(true) && app.sends());
            assert!(claim(&folder).is_err());
            // An app that no longer sends usage makes room for an agent.
            assert!(!app.follow(false) && !app.sends());
            claim(&folder).unwrap();
        }
        #[cfg(not(windows))]
        drop(agent);
    }
}
