//! Hears a shortcut in any app, through X11 or macOS.

use super::{Action, Binding, dispatch};
use eframe::egui::Context;
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::cell::{Cell, RefCell};
use std::sync::mpsc::Sender;

pub(super) struct Listener {
    manager: GlobalHotKeyManager,
    known: RefCell<Vec<(i32, HotKey)>>,
    active: Cell<Option<Binding>>,
}

impl Listener {
    pub(super) fn open(sender: Sender<Action>, ctx: Context) -> Option<Self> {
        #[cfg(target_os = "linux")]
        if !crate::windows::system::uses_x11() {
            return None;
        }
        let manager = GlobalHotKeyManager::new().ok()?;
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state == HotKeyState::Pressed {
                dispatch(&sender, &ctx, Action::Shortcut);
            }
        }));
        Some(Self {
            manager,
            known: RefCell::default(),
            active: Cell::default(),
        })
    }

    pub(super) fn active(&self) -> Option<Binding> {
        self.active.get()
    }

    pub(super) fn set_active(&self, binding: Option<Binding>) {
        self.active.set(binding);
    }

    pub(super) fn register(&self, Binding { id, chord }: Binding) -> bool {
        let Ok(hotkey) = chord.to_string().parse::<HotKey>() else {
            return false;
        };
        let registered = self.manager.register(hotkey).is_ok();
        if registered {
            self.known.borrow_mut().push((id, hotkey));
        }
        registered
    }

    pub(super) fn unregister(&self, id: i32) {
        self.known.borrow_mut().retain(|(known, hotkey)| {
            if *known == id {
                let _ = self.manager.unregister(*hotkey);
            }
            *known != id
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::Chord;
    use super::*;

    #[test]
    fn every_kind_of_shortcut_has_a_key_here() {
        for text in [
            "Ctrl+Alt+T",
            "Alt+Space",
            "Ctrl+Shift+F5",
            "Ctrl+7",
            "Ctrl+Tab",
            "Alt+Enter",
        ] {
            let chord = Chord::parse(text).unwrap().unwrap();
            assert_eq!(chord.to_string(), text);
            assert!(chord.to_string().parse::<HotKey>().is_ok(), "{text}");
        }
    }
}
