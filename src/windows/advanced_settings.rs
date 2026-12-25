use super::tool_limits::read_cli_version;
use crate::desktop_locale::{fill, phrase};
use crate::desktop_look::rows::{button_row, fold_card, note};
use eframe::egui::{self, Context, Ui, ViewportId};
use semver::Version;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use windows_sys::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows_sys::w;

enum VersionCheck {
    Unchecked,
    Checking(Receiver<Option<Version>>),
    Checked(Option<Version>),
}

pub(super) struct Settings {
    scanner: PathBuf,
    profile: PathBuf,
    version: VersionCheck,
    open_failed: bool,
}

impl Settings {
    pub(super) fn new(scanner: PathBuf, profile: PathBuf) -> Self {
        Self {
            scanner,
            profile,
            version: VersionCheck::Unchecked,
            open_failed: false,
        }
    }

    fn check_version(&mut self, ctx: &Context) {
        let scanner = self.scanner.clone();
        let wake = ctx.clone();
        let (send, receive) = mpsc::channel();
        self.version = match thread::Builder::new()
            .name("tokscale-version".into())
            .spawn(move || {
                let version = read_cli_version(&scanner).as_deref().and_then(version);
                let _ = send.send(version);
                wake.request_repaint_of(ViewportId::ROOT);
            }) {
            Ok(_) => VersionCheck::Checking(receive),
            Err(_) => VersionCheck::Checked(None),
        };
    }

    /// Returns whether the proxy was saved and whether the setup should open again.
    pub(super) fn ui(&mut self, ui: &mut Ui, proxy: impl FnOnce(&mut Ui) -> bool) -> (bool, bool) {
        let mut proxy_saved = false;
        let mut replay = false;
        fold_card(ui, "Advanced", "Proxy & config", None, |ui| {
            proxy_saved = proxy(ui);
            ui.add_space(6.0);
            if matches!(self.version, VersionCheck::Unchecked) {
                self.check_version(ui.ctx());
            }
            if let VersionCheck::Checking(result) = &self.version {
                match result.try_recv() {
                    Ok(version) => self.version = VersionCheck::Checked(version),
                    Err(TryRecvError::Disconnected) => self.version = VersionCheck::Checked(None),
                    Err(TryRecvError::Empty) => {}
                }
            }
            let (message, ready) = match &self.version {
                VersionCheck::Unchecked | VersionCheck::Checking(_) => {
                    ("Checking the installed version…".to_owned(), false)
                }
                VersionCheck::Checked(Some(version)) => {
                    let gaps: [(&str, &dyn std::fmt::Display); 1] = [("version", version)];
                    (fill(ui, "Installed version {version}", &gaps), true)
                }
                VersionCheck::Checked(None) => ("Installed version unavailable".to_owned(), true),
            };
            if button_row(ui, "Tokscale", "Check again", ready).clicked() {
                self.check_version(ui.ctx());
            }
            note(ui, &message);
            ui.hyperlink_to(
                egui::RichText::new(phrase(ui, "Tokscale project")).small(),
                "https://github.com/junhoyeo/tokscale",
            );
            if button_row(ui, "Profile", "Open profile folder", true).clicked() {
                self.open_failed = !open_profile(&self.profile);
            }
            if self.open_failed {
                note(ui, "Could not open the profile folder.");
            }
            let replayed = button_row(ui, "First-launch walkthrough", "Replay setup", true);
            replay = replayed.clicked();
        });
        (proxy_saved, replay)
    }
}

pub(super) fn version(output: &[u8]) -> Option<Version> {
    if output.len() > 128 {
        return None;
    }
    let text = std::str::from_utf8(output).ok()?.trim();
    let number = text.strip_prefix("tokscale ").unwrap_or(text);
    Version::parse(number.strip_prefix('v').unwrap_or(number)).ok()
}

fn open_profile(path: &Path) -> bool {
    path.is_absolute() && std::fs::create_dir_all(path).is_ok() && open_folder(path)
}

/// Shows a folder in Explorer, or the one that a file is in.
pub(super) fn open_folder(path: &Path) -> bool {
    let folder = if path.is_dir() {
        Some(path)
    } else {
        path.parent().filter(|folder| folder.is_dir())
    };
    let Some(path) = folder.filter(|folder| folder.is_absolute()) else {
        return false;
    };
    let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // Shell extensions use the calling thread's apartment. Pass the terminated
    // folder path separately from the optional command arguments.
    unsafe {
        let initialized = CoInitializeEx(
            null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        );
        if initialized < 0 {
            return false;
        }
        let result = ShellExecuteW(
            null_mut(),
            w!("open"),
            path.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        );
        CoUninitialize();
        result as isize > 32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_the_tokscale_version() {
        let expected = Version::parse("4.25.0-rc.2").unwrap();
        assert_eq!(version(b"tokscale v4.25.0-rc.2\r\n"), Some(expected));
        assert_eq!(version(b"4.25.0").unwrap().to_string(), "4.25.0");
        for rejected in [
            b"".as_slice(),
            b"4.25.0\nC:\\other-profile",
            b"other-cli 4.25.0",
            b"tokscale 4.25.0\rtest",
            b"\xff",
            &[b'1'; 129],
        ] {
            assert_eq!(version(rejected), None);
        }
    }

    #[test]
    fn does_not_open_a_relative_path_or_existing_file() {
        assert!(!open_profile(Path::new("relative-profile")));
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(!open_profile(file.path()));
    }
}
