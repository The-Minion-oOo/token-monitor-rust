use super::tool_limits::read_cli_version;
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

    pub(super) fn ui(&mut self, ui: &mut Ui, proxy: impl FnOnce(&mut Ui) -> bool) -> bool {
        let mut proxy_saved = false;
        egui::CollapsingHeader::new("Advanced")
            .id_salt("general-advanced")
            .show(ui, |ui| {
                proxy_saved = proxy(ui);
                ui.separator();
                if matches!(self.version, VersionCheck::Unchecked) {
                    self.check_version(ui.ctx());
                }
                if let VersionCheck::Checking(result) = &self.version {
                    match result.try_recv() {
                        Ok(version) => self.version = VersionCheck::Checked(version),
                        Err(TryRecvError::Disconnected) => {
                            self.version = VersionCheck::Checked(None)
                        }
                        Err(TryRecvError::Empty) => {}
                    }
                }
                ui.strong("Tokscale");
                ui.horizontal_wrapped(|ui| {
                    match &self.version {
                        VersionCheck::Unchecked | VersionCheck::Checking(_) => {
                            ui.label("Checking the installed version…");
                        }
                        VersionCheck::Checked(Some(version)) => {
                            ui.label(format!("Installed version {version}"));
                        }
                        VersionCheck::Checked(None) => {
                            ui.label("Installed version unavailable");
                        }
                    }
                    if ui
                        .add_enabled(
                            matches!(self.version, VersionCheck::Checked(_)),
                            egui::Button::new("Check again"),
                        )
                        .clicked()
                    {
                        self.check_version(ui.ctx());
                    }
                });
                ui.hyperlink_to("Tokscale project", "https://github.com/junhoyeo/tokscale");
                ui.separator();
                ui.strong("Profile");
                if ui.button("Open profile folder").clicked() {
                    self.open_failed = !open_profile(&self.profile);
                }
                if self.open_failed {
                    ui.label("Could not open the profile folder.");
                }
            });
        proxy_saved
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
    if !path.is_absolute() || std::fs::create_dir_all(path).is_err() || !path.is_dir() {
        return false;
    }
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
