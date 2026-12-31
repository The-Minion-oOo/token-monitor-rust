use crate::desktop_locale::phrase;
use crate::desktop_locale::{self, Text};
use crate::desktop_look::rows::{note, switch_row};
use eframe::egui::{Button, Ui};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
};
use windows_sys::core::PCWSTR;
use windows_sys::w;

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE: PCWSTR = w!("Token Monitor Rust");
const MAX_COMMAND: usize = 260;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Status {
    Off,
    On,
    AnotherCopy,
}

fn command(exe: &Path) -> io::Result<Vec<u16>> {
    let quote = u16::from(b'"');
    let path: Vec<u16> = exe.as_os_str().encode_wide().collect();
    if path.is_empty() || !exe.is_absolute() || path.iter().any(|&ch| ch == 0 || ch == quote) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid app path",
        ));
    }
    let mut command = vec![quote];
    command.extend(path);
    command.push(quote);
    if command.len() > MAX_COMMAND {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Sign-in command is too long",
        ));
    }
    command.push(0);
    Ok(command)
}

/// What versions before this one registered. It kept the window closed.
fn quiet(command: &[u16]) -> Vec<u16> {
    let command = command.strip_suffix(&[0]).unwrap_or(command);
    let flag = " --start-in-tray\0".encode_utf16();
    command.iter().copied().chain(flag).collect()
}

fn read(key: PCWSTR) -> io::Result<Option<Vec<u16>>> {
    let mut buffer = [0u16; MAX_COMMAND + 1];
    let mut bytes = size_of_val(&buffer) as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            VALUE,
            RRF_RT_REG_SZ,
            null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    match result {
        ERROR_FILE_NOT_FOUND => Ok(None),
        ERROR_SUCCESS => {
            let units = bytes as usize / size_of::<u16>();
            Ok(Some(buffer[..units].to_vec()))
        }
        error => Err(io::Error::from_raw_os_error(error as i32)),
    }
}

struct OpenKey(HKEY);

impl Drop for OpenKey {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

fn write(key: PCWSTR, command: Option<&[u16]>) -> io::Result<()> {
    let mut handle = null_mut();
    let opened = if command.is_some() {
        unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                key,
                0,
                null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                null(),
                &mut handle,
                null_mut(),
            )
        }
    } else {
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, key, 0, KEY_SET_VALUE, &mut handle) }
    };
    if opened == ERROR_FILE_NOT_FOUND && command.is_none() {
        return Ok(());
    }
    result(opened)?;
    let handle = OpenKey(handle);
    if let Some(command) = command {
        let bytes = size_of_val(command) as u32;
        result(unsafe {
            RegSetValueExW(handle.0, VALUE, 0, REG_SZ, command.as_ptr().cast(), bytes)
        })
    } else {
        let deleted = unsafe { RegDeleteValueW(handle.0, VALUE) };
        if deleted == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            result(deleted)
        }
    }
}

fn result(code: WIN32_ERROR) -> io::Result<()> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code as i32))
    }
}

struct Entry {
    executable: Vec<u16>,
    registered: Option<Vec<u16>>,
}

impl Entry {
    fn status(&self) -> Status {
        match self.registered.as_deref() {
            None => Status::Off,
            Some(value) if value == self.executable => Status::On,
            Some(_) => Status::AnotherCopy,
        }
    }

    /// Lets this copy open its window at sign-in, where an earlier version of it kept it closed.
    fn renew(&mut self, key: PCWSTR) {
        if self.registered == Some(quiet(&self.executable))
            && matches!(self.update(key, true), Ok(true))
        {
            self.registered = Some(self.executable.clone());
        }
    }

    fn update(&self, key: PCWSTR, enable: bool) -> io::Result<bool> {
        if read(key)? != self.registered {
            return Ok(false);
        }
        write(key, enable.then_some(&self.executable))?;
        Ok(true)
    }
}

pub(super) struct Settings {
    benchmark: bool,
    isolated_profile: bool,
    entry: Option<Entry>,
    message: Option<&'static str>,
}

impl Settings {
    pub(super) fn new(benchmark: bool, isolated_profile: bool) -> Self {
        Self {
            benchmark,
            isolated_profile,
            entry: None,
            message: None,
        }
    }

    pub(super) fn refresh(&mut self) {
        if self.benchmark || self.isolated_profile {
            return;
        }
        self.message = None;
        self.entry = std::env::current_exe()
            .and_then(|exe| command(&exe))
            .ok()
            .and_then(|executable| match read(RUN) {
                Ok(registered) => {
                    let mut entry = Entry {
                        executable,
                        registered,
                    };
                    entry.renew(RUN);
                    Some(entry)
                }
                Err(_) => {
                    self.message = Some("Could not read the Windows sign-in entry.");
                    None
                }
            });
    }

    /// Whether this copy starts at sign-in. `None` where that can't be changed.
    pub(super) fn enabled(&self) -> Option<bool> {
        let entry = self.entry.as_ref()?;
        Some(entry.status() == Status::On)
    }

    /// Returns whether the change is in effect.
    pub(super) fn set(&mut self, enable: bool) -> bool {
        let Some(entry) = &self.entry else {
            return false;
        };
        let changed = entry.update(RUN, enable);
        self.refresh();
        matches!(changed, Ok(true)) && self.enabled() == Some(enable)
    }

    pub(super) fn ui(&mut self, ui: &mut Ui) {
        let label = desktop_locale::text(ui, Text::StartAtLogin);
        let Some(entry) = &self.entry else {
            ui.add_enabled_ui(false, |ui| switch_row(ui, label, &mut false));
            note(
                ui,
                self.message.unwrap_or(if self.benchmark {
                    "Sign-in changes are unavailable during a benchmark."
                } else if self.isolated_profile {
                    "Manage sign-in from your main Token Monitor Rust profile."
                } else {
                    "Windows could not use this executable path for sign-in."
                }),
            );
            return;
        };
        let status = entry.status();
        let mut enabled = status == Status::On;
        let toggled = switch_row(ui, label, &mut enabled);
        let mut remove_old = false;
        if status == Status::AnotherCopy {
            note(
                ui,
                "Another copy is registered. Enable this copy to update the entry.",
            );
            remove_old = ui
                .add(Button::new(phrase(ui, "Remove old entry")))
                .clicked();
        }
        if toggled || remove_old {
            let changed = entry.update(RUN, enabled && !remove_old);
            self.refresh();
            self.message = match changed {
                Ok(true) => self.message,
                Ok(false) => Some("The sign-in entry changed. Review it and try again."),
                Err(_) => Some("Could not change the Windows sign-in entry."),
            };
        }
        if let Some(message) = self.message {
            note(ui, message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Registry::RegDeleteKeyW;

    #[test]
    fn quotes_only_the_absolute_executable_and_limits_the_run_command() {
        let path = Path::new(r"C:\Program Files\Token Monitor\token-monitor-rust.exe");
        let cmd = command(path).unwrap();
        let decoded = String::from_utf16(&cmd[..cmd.len() - 1]).unwrap();
        assert_eq!(decoded, format!("\"{}\"", path.display()));
        assert_eq!(cmd.last(), Some(&0));
        assert!(command(Path::new("token-monitor-rust.exe")).is_err());
        assert!(
            command(Path::new(&format!(
                r"C:\{}\token-monitor-rust.exe",
                "x".repeat(260)
            )))
            .is_err()
        );
    }

    #[test]
    fn native_registry_entry_can_be_read_repointed_and_removed() {
        struct TestKey(Vec<u16>);
        impl Drop for TestKey {
            fn drop(&mut self) {
                unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, self.0.as_ptr()) };
            }
        }
        let key = TestKey(
            format!(
                "Software\\TokenMonitorRustSignInTest-{}\0",
                std::process::id()
            )
            .encode_utf16()
            .collect(),
        );
        let key_path = key.0.as_ptr();
        let first = command(Path::new(r"C:\Old copy\token-monitor-rust.exe")).unwrap();
        let second = command(Path::new(r"C:\New copy\token-monitor-rust.exe")).unwrap();
        let mut entry = Entry {
            executable: first.clone(),
            registered: read(key_path).unwrap(),
        };
        assert!(entry.status() == Status::Off);
        assert!(entry.update(key_path, true).unwrap());
        entry.registered = read(key_path).unwrap();
        assert!(entry.status() == Status::On);
        write(key_path, Some(&second)).unwrap();
        assert!(!entry.update(key_path, false).unwrap());
        assert_eq!(read(key_path).unwrap(), Some(second.clone()));
        entry.registered = read(key_path).unwrap();
        assert!(entry.status() == Status::AnotherCopy);
        entry.executable = second;
        assert!(entry.status() == Status::On);
        assert!(entry.update(key_path, false).unwrap());
        write(key_path, None).unwrap();
        // An earlier version of this copy kept the window closed. Another copy stays as it is.
        for (before, status) in [
            (quiet(&entry.executable), Status::On),
            (quiet(&first), Status::AnotherCopy),
        ] {
            write(key_path, Some(&before)).unwrap();
            entry.registered = read(key_path).unwrap();
            entry.renew(key_path);
            assert!(entry.status() == status);
            assert_eq!(read(key_path).unwrap(), entry.registered);
        }
        write(key_path, None).unwrap();
        assert!(read(key_path).unwrap().is_none());
    }
}
