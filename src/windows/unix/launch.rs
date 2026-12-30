//! Where the app finds its files at the start. It also lets a second launch show the window that
//! already runs for the same profile.

#[cfg_attr(target_os = "linux", path = "start.rs")]
#[cfg_attr(target_os = "macos", path = "../mac/start.rs")]
mod start;

use sha2::{Digest, Sha256};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::{env, fs, io};

pub(super) use start::*;

/// The scanner that somebody chose. A name without a folder is one that the shell finds.
pub(super) fn scanner(path: PathBuf) -> io::Result<PathBuf> {
    match path.components().count() {
        1 => Ok(installed(&path).unwrap_or(path)),
        _ => std::path::absolute(path),
    }
}

fn installed(name: &Path) -> Option<PathBuf> {
    let paths = env::var_os("PATH")?;
    let mut files = env::split_paths(&paths).map(|folder| folder.join(name));
    files.find(|file| file.is_absolute() && file.is_file())
}

pub(super) struct Signal(PathBuf);

impl Signal {
    /// The socket lies in the user's own runtime folder. Its name only holds a hash of the
    /// profile folder, because a socket's path can't be long.
    pub(super) fn open(profile: &Path) -> Option<Self> {
        let profile = profile.canonicalize().ok()?;
        let hash = Sha256::digest(profile.as_os_str().as_encoded_bytes());
        let name: String = hash
            .iter()
            .take(8)
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let runtime = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        let folder = runtime.filter(|folder| folder.is_absolute() && folder.is_dir());
        let folder = folder.unwrap_or(profile);
        Some(Self(folder.join(format!("token-monitor-{name}.sock"))))
    }

    pub(super) fn notify(&self) {
        if let Ok(socket) = UnixDatagram::unbound() {
            let _ = socket.send_to(b"show", &self.0);
        }
    }

    /// Waits for the next launch. Only the app that holds the profile calls this.
    pub(super) fn wait(&self) -> bool {
        // One that a crash left behind belongs to nobody.
        let _ = fs::remove_file(&self.0);
        let Ok(socket) = UnixDatagram::bind(&self.0) else {
            return false;
        };
        socket.recv(&mut [0; 8]).is_ok()
    }
}
