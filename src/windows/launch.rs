//! Where the app finds its files at the start. It also lets a second launch show the window that
//! already runs for the same profile.

use eframe::egui::ViewportBuilder;
use sha2::{Digest, Sha256};
use std::fmt::Write;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::null;
use std::{env, io};
use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForSingleObject,
};

/// The folder with everything that the app keeps.
pub(super) fn app_data(home: &Path) -> io::Result<PathBuf> {
    let local = super::path_env("LOCALAPPDATA").unwrap_or_else(|| home.join(r"AppData\Local"));
    std::path::absolute(local.join("TokenMonitorRust"))
}

/// The scanner that somebody chose.
pub(super) fn scanner(path: PathBuf) -> io::Result<PathBuf> {
    std::path::absolute(path)
}

/// The scanner beside this program, or the one of an installed Token Monitor.
pub(super) fn bundled_scanner(home: &Path) -> io::Result<PathBuf> {
    let bundled = env::current_exe()?.with_file_name("tokscale.exe");
    if bundled.is_file() {
        return Ok(bundled);
    }
    let local = super::path_env("LOCALAPPDATA").unwrap_or_else(|| home.join(r"AppData\Local"));
    std::path::absolute(local.join(
        r"Programs\token-monitor\resources\app.asar.unpacked\node_modules\@tokscale\cli-win32-x64-msvc\bin\tokscale.exe",
    ))
}

/// Windows needs nothing more for a window of the app.
pub(super) fn window(window: ViewportBuilder) -> ViewportBuilder {
    window
}

pub(super) fn event_loop() -> Option<eframe::EventLoopBuilderHook> {
    None
}

pub(super) struct Signal(OwnedHandle);

impl Signal {
    /// Other users can see the name of the event but cannot open it, so the
    /// name only holds a hash of the profile folder.
    pub(super) fn open(profile: &Path) -> Option<Self> {
        let profile = profile.canonicalize().ok()?;
        let mut name = String::from("Local\\TokenMonitorRust-");
        for byte in Sha256::digest(profile.as_os_str().as_encoded_bytes()) {
            let _ = write!(name, "{byte:02x}");
        }
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // The default security gives access to this user and Windows itself.
        // Each notification wakes one wait.
        let event = unsafe { CreateEventW(null(), 0, 0, name.as_ptr()) };
        (!event.is_null()).then(|| Self(unsafe { OwnedHandle::from_raw_handle(event) }))
    }

    pub(super) fn notify(&self) {
        unsafe { SetEvent(self.0.as_raw_handle()) };
    }

    pub(super) fn wait(&self) -> bool {
        self.wait_for(INFINITE)
    }

    fn wait_for(&self, milliseconds: u32) -> bool {
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), milliseconds) == WAIT_OBJECT_0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_launch_only_reaches_the_window_of_its_own_profile() {
        let [first, other] = [(); 2].map(|()| tempfile::tempdir().unwrap());
        let running = Signal::open(first.path()).unwrap();
        let unrelated = Signal::open(other.path()).unwrap();
        // The launch can come before the window starts to listen.
        Signal::open(&first.path().join(".")).unwrap().notify();
        assert!(!unrelated.wait_for(0));
        assert!(running.wait_for(0));
        assert!(!running.wait_for(0));
        assert!(Signal::open(&first.path().join("missing")).is_none());
    }
}
