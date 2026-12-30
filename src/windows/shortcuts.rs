use super::{
    Action, BenchmarkEvent, dispatch, emit_benchmark, profile_json,
    surface::{Popup, popup_message},
};
use crate::desktop_locale::{fill, phrase};
use crate::desktop_look::rows::{BUTTON_ROW, note, of_height, row, text_width};
use eframe::egui::{Button, Context, Event, Key, Modifiers, Ui};
use serde::{Deserialize, Serialize};
use std::fmt::{self, Display};
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, mpsc::Sender};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey,
};
use windows_sys::Win32::UI::WindowsAndMessaging::WM_HOTKEY;
use windows_sys::w;

const INVALID: &str = "Use Ctrl or Alt, optionally Shift, and a letter, number, F1–F24 (except F12), Space, Tab, or Enter.";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Chord {
    modifiers: u32,
    key: u32,
}

impl Chord {
    fn parse(text: &str) -> Result<Option<Self>, &'static str> {
        if text.trim().is_empty() {
            return Ok(None);
        }
        let mut parts = text.split('+').map(str::trim).peekable();
        let mut modifiers = 0;
        while let Some(part) = parts.next() {
            let upper = part.to_ascii_uppercase();
            if parts.peek().is_none() {
                if modifiers & (MOD_CONTROL | MOD_ALT) == 0 {
                    return Err(INVALID);
                }
                let key = match upper.as_str() {
                    "SPACE" => 0x20,
                    "TAB" => 0x09,
                    "ENTER" | "RETURN" => 0x0d,
                    key if matches!(key.as_bytes(), [b'A'..=b'Z' | b'0'..=b'9']) => {
                        u32::from(key.as_bytes()[0])
                    }
                    key => {
                        let n = key
                            .strip_prefix('F')
                            .and_then(|n| n.parse::<u32>().ok())
                            .ok_or(INVALID)?;
                        if !(1..=24).contains(&n) || n == 12 {
                            return Err(INVALID);
                        }
                        0x6f + n
                    }
                };
                return Ok(Some(Self { modifiers, key }));
            }
            let flag = match upper.as_str() {
                "CTRL" | "CONTROL" => MOD_CONTROL,
                "ALT" => MOD_ALT,
                "SHIFT" => MOD_SHIFT,
                _ => return Err(INVALID),
            };
            if modifiers & flag != 0 {
                return Err(INVALID);
            }
            modifiers |= flag;
        }
        Err(INVALID)
    }

    fn from_key(key: Key, modifiers: Modifiers) -> Result<Option<Self>, &'static str> {
        let mut text = String::new();
        for (pressed, label) in [
            (modifiers.ctrl, "Ctrl+"),
            (modifiers.alt, "Alt+"),
            (modifiers.shift, "Shift+"),
        ] {
            if pressed {
                text.push_str(label);
            }
        }
        text.push_str(key.name());
        Self::parse(&text)
    }
}

impl Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (flag, label) in [
            (MOD_CONTROL, "Ctrl+"),
            (MOD_ALT, "Alt+"),
            (MOD_SHIFT, "Shift+"),
        ] {
            if self.modifiers & flag != 0 {
                f.write_str(label)?;
            }
        }
        match self.key {
            0x20 => f.write_str("Space"),
            0x09 => f.write_str("Tab"),
            0x0d => f.write_str("Enter"),
            0x70..=0x87 => write!(f, "F{}", self.key - 0x6f),
            key => write!(f, "{}", char::from(key as u8)),
        }
    }
}

#[derive(Clone, Copy)]
struct Binding {
    id: i32,
    chord: Chord,
}

struct Receiver {
    active: Option<Binding>,
    sender: Sender<Action>,
    ctx: Context,
}

impl Receiver {
    fn create(sender: Sender<Action>, ctx: Context) -> Option<Popup<Self>> {
        static REGISTERED: OnceLock<bool> = OnceLock::new();
        Popup::open(
            &REGISTERED,
            w!("TokenMonitorRustShortcut"),
            w!("Token Monitor Rust Shortcut"),
            Some(window_proc),
            false,
            Self {
                active: None,
                sender,
                ctx,
            },
        )
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        popup_message::<Receiver>(window, message, wparam, lparam, |state| {
            if message != WM_HOTKEY {
                return false;
            }
            if let Some(active) = state.active
                && active.id as usize == wparam
                && active.chord.modifiers == (lparam as u32 & (MOD_CONTROL | MOD_ALT | MOD_SHIFT))
                && active.chord.key == (lparam as u32 >> 16)
            {
                dispatch(&state.sender, &state.ctx, Action::Shortcut);
            }
            true
        })
    }
}

fn register(window: HWND, chord: Chord, id: i32) -> bool {
    unsafe { RegisterHotKey(window, id, chord.modifiers | MOD_NOREPEAT, chord.key) != 0 }
}

fn unregister(window: HWND, id: i32) {
    unsafe { UnregisterHotKey(window, id) };
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    toggle: String,
}

pub(super) struct Settings {
    path: PathBuf,
    saved: String,
    draft: String,
    recording: bool,
    unreadable: bool,
    message: Option<Status>,
    receiver: Option<Popup<Receiver>>,
    sender: Sender<Action>,
    ctx: Context,
    benchmark: bool,
}

impl Settings {
    pub(super) fn open(root: &Path, sender: Sender<Action>, ctx: Context, benchmark: bool) -> Self {
        let path = root.join("shortcuts.json");
        let loaded = profile_json::read::<Saved>(&path);
        let unreadable = loaded.is_err();
        let saved = loaded.unwrap_or_default().toggle;
        let mut this = Self {
            path,
            draft: saved.clone(),
            saved,
            recording: false,
            unreadable,
            message: None,
            receiver: None,
            sender,
            ctx,
            benchmark,
        };
        if !this.saved.is_empty() {
            this.message = this.apply(false).err();
        }
        this
    }

    pub(super) fn is_recording(&self) -> bool {
        self.recording
    }

    pub(super) fn stop_recording(&mut self) {
        self.recording = false;
    }

    fn active(&self) -> Option<Binding> {
        self.receiver
            .as_ref()
            .and_then(|receiver| receiver.state.borrow().active)
    }

    fn apply(&mut self, save: bool) -> Result<(), Status> {
        let chord = Chord::parse(&self.draft)?;
        let previous = self.active();
        let changed = chord != previous.map(|binding| binding.chord);
        let mut next = previous;
        if changed && let Some(chord) = chord {
            if self.receiver.is_none() {
                self.receiver = Receiver::create(self.sender.clone(), self.ctx.clone());
            }
            let receiver = self
                .receiver
                .as_ref()
                .ok_or("Windows could not open the shortcut listener.")?;
            let id = if previous.is_some_and(|binding| binding.id == 1) {
                2
            } else {
                1
            };
            if !register(receiver.window, chord, id) {
                if previous.is_none() {
                    self.receiver = None;
                }
                self.report("unavailable");
                return Err(Status::Taken(chord.to_string()));
            }
            next = Some(Binding { id, chord });
        } else if changed {
            next = None;
        }

        if save {
            let value = Saved {
                toggle: chord.map_or_else(String::new, |chord| chord.to_string()),
            };
            if profile_json::write(&self.path, &value).is_err() {
                if changed && let (Some(receiver), Some(binding)) = (&self.receiver, next) {
                    unregister(receiver.window, binding.id);
                }
                if previous.is_none() {
                    self.receiver = None;
                }
                return Err("Could not save the shortcut.".into());
            }
            self.saved = value.toggle;
            self.draft.clone_from(&self.saved);
            self.unreadable = false;
        }

        if changed && let Some(receiver) = &self.receiver {
            receiver.state.borrow_mut().active = next;
            if let Some(previous) = previous {
                unregister(receiver.window, previous.id);
            }
        }
        if next.is_none() {
            self.receiver = None;
        }
        self.report(if next.is_some() { "registered" } else { "off" });
        Ok(())
    }

    fn report(&self, status: &'static str) {
        if self.benchmark {
            emit_benchmark(BenchmarkEvent::ShortcutRegistration {
                status,
                active: self.active().is_some(),
            });
        }
    }

    pub(super) fn ui(&mut self, ui: &mut Ui) {
        let mut changed = false;
        if !ui.input(|input| input.focused) {
            self.stop_recording();
        }
        if self.recording {
            ui.input_mut(|input| {
                input.events.retain(|event| {
                    let Event::Key {
                        key,
                        modifiers,
                        pressed: true,
                        repeat: false,
                        ..
                    } = event
                    else {
                        return !matches!(
                            event,
                            Event::Text(_) | Event::Copy | Event::Cut | Event::Paste(_)
                        );
                    };
                    if !self.recording {
                        return false;
                    }
                    if *key == Key::Escape {
                        self.message = None;
                        self.stop_recording();
                        return false;
                    }
                    if matches!(key, Key::Delete | Key::Backspace)
                        && !modifiers.ctrl
                        && !modifiers.alt
                        && !modifiers.shift
                    {
                        self.draft.clear();
                        changed = true;
                        self.stop_recording();
                        return false;
                    }
                    if let Ok(Some(chord)) = Chord::from_key(*key, *modifiers) {
                        self.draft = chord.to_string();
                        changed = true;
                        self.stop_recording();
                        return false;
                    }
                    self.message = Some(INVALID.into());
                    false
                });
            });
        }
        if changed {
            self.save_draft();
        }
        let value = if self.recording {
            phrase(ui, "Recording...")
        } else if self.saved.is_empty() {
            phrase(ui, "Record")
        } else {
            &self.saved
        }
        .to_owned();
        let padding = 4.0 * ui.spacing().button_padding.x + ui.spacing().item_spacing.x;
        let width = text_width(ui, &value) + text_width(ui, phrase(ui, "Clear")) + padding;
        let buttons = |ui: &mut Ui, _| {
            let clear = ui.add_enabled(self.can_clear(), Button::new(phrase(ui, "Clear")));
            if clear.clicked() {
                self.stop_recording();
                self.draft.clear();
                self.save_draft();
            }
            if ui
                .add(Button::new(&value).selected(self.recording))
                .clicked()
            {
                self.recording = !self.recording;
                self.message = None;
            }
        };
        of_height(ui, BUTTON_ROW, |ui| {
            row(ui, "Shortcut", None, width, buttons)
        });
        let status = self.message.clone().unwrap_or_else(|| self.status());
        match status {
            Status::Text(text) => note(ui, text),
            Status::Taken(shortcut) => {
                let text = "Could not register {shortcut}. It may conflict with another app.";
                note(ui, fill(ui, text, &[("shortcut", &shortcut)]));
            }
        }
    }

    fn status(&self) -> Status {
        if self.recording {
            "Press a shortcut. Esc cancels.".into()
        } else if self.unreadable {
            "Could not read the saved shortcut.".into()
        } else if !self.saved.is_empty() && self.active().is_none() {
            Status::Taken(self.saved.clone())
        } else {
            "Record a global shortcut to show or hide the window.".into()
        }
    }

    fn can_clear(&self) -> bool {
        self.recording || self.unreadable || !self.saved.is_empty()
    }

    /// Saves a recorded or cleared shortcut. A failure keeps the previous one.
    fn save_draft(&mut self) {
        self.message = self.apply(true).err();
        if self.message.is_some() {
            self.draft.clone_from(&self.saved);
        }
    }
}

/// The line under the shortcut.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Status {
    Text(&'static str),
    /// Windows or another app uses this shortcut.
    Taken(String),
}

impl From<&'static str> for Status {
    fn from(text: &'static str) -> Self {
        Self::Text(text)
    }
}

impl Drop for Settings {
    fn drop(&mut self) {
        if let (Some(receiver), Some(binding)) = (&self.receiver, self.active()) {
            unregister(receiver.window, binding.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_supported_chords() {
        for (input, expected) in [
            (" alt + shift + ctrl + a ", "Ctrl+Alt+Shift+A"),
            ("Ctrl+F24", "Ctrl+F24"),
            ("Alt+space", "Alt+Space"),
            ("Control+return", "Ctrl+Enter"),
        ] {
            let chord = Chord::parse(input).unwrap().unwrap();
            assert_eq!(chord.to_string(), expected);
            assert_eq!(Chord::parse(expected).unwrap(), Some(chord));
        }
        assert_eq!(Chord::parse(" "), Ok(None));
        for input in [
            "F1",
            "Shift+A",
            "Ctrl+Ctrl+E",
            "Win+A",
            "Alt+F12",
            "Ctrl+F25",
            "Ctrl+",
            "Ctrl++A",
            "Ctrl+Ω",
        ] {
            assert!(Chord::parse(input).is_err(), "{input}");
        }
    }

    #[test]
    fn windows_conflicts_and_failed_writes_keep_the_previous_binding() {
        let root =
            std::env::temp_dir().join(format!("token-monitor-hotkey-test-{}", std::process::id()));
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(self.0.join("shortcuts.json"));
                let _ = std::fs::remove_dir(&self.0);
            }
        }
        std::fs::create_dir(&root).unwrap();
        let scratch = Scratch(root);
        let (tx, _rx) = std::sync::mpsc::channel();
        let ctx = Context::default();
        let blocker = Receiver::create(tx.clone(), ctx.clone()).unwrap();
        let taken = Chord::parse("Ctrl+Alt+Shift+F23").unwrap().unwrap();
        assert!(register(blocker.window, taken, 1));
        let mut settings = Settings::open(&scratch.0, tx, ctx, false);
        assert!(!settings.can_clear());
        settings.saved = taken.to_string();
        assert_eq!(settings.status(), Status::Taken(taken.to_string()));
        settings.saved.clear();
        settings.draft = "Ctrl+Alt+Shift+F22".into();
        settings.apply(true).unwrap();
        assert!(settings.can_clear());
        let original = settings.active().unwrap().chord;

        settings.draft = taken.to_string();
        assert!(settings.apply(true).is_err());
        assert_eq!(settings.active().unwrap().chord, original);
        let disk = profile_json::read::<Saved>(&settings.path).unwrap();
        assert_eq!(disk.toggle, original.to_string());

        unregister(blocker.window, 1);
        let real_path = settings.path.clone();
        // An existing file cannot be used as the settings directory.
        settings.path = real_path.join("settings.json");
        assert!(settings.apply(true).is_err());
        assert_eq!(settings.active().unwrap().chord, original);
        assert!(register(blocker.window, taken, 1));
        unregister(blocker.window, 1);

        settings.path = real_path;
        settings.apply(true).unwrap();
        assert_eq!(settings.active().unwrap().chord, taken);
        assert!(register(blocker.window, original, 2));
        unregister(blocker.window, 2);
        drop(settings);
        assert!(register(blocker.window, taken, 1));
        unregister(blocker.window, 1);
    }
}
