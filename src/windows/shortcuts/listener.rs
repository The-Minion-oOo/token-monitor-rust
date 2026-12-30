//! Hears a shortcut in any app through Windows.

use super::{Action, Binding, dispatch};
use crate::windows::surface::{Popup, popup_message};
use eframe::egui::Context;
use std::sync::{OnceLock, mpsc::Sender};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey,
};
use windows_sys::Win32::UI::WindowsAndMessaging::WM_HOTKEY;
use windows_sys::w;

struct Receiver {
    active: Option<Binding>,
    sender: Sender<Action>,
    ctx: Context,
}

pub(super) struct Listener(Popup<Receiver>);

impl Listener {
    pub(super) fn open(sender: Sender<Action>, ctx: Context) -> Option<Self> {
        static REGISTERED: OnceLock<bool> = OnceLock::new();
        let receiver = Receiver {
            active: None,
            sender,
            ctx,
        };
        let popup = Popup::open(
            &REGISTERED,
            w!("TokenMonitorRustShortcut"),
            w!("Token Monitor Rust Shortcut"),
            Some(window_proc),
            false,
            receiver,
        );
        popup.map(Self)
    }

    pub(super) fn active(&self) -> Option<Binding> {
        self.0.state.borrow().active
    }

    pub(super) fn set_active(&self, binding: Option<Binding>) {
        self.0.state.borrow_mut().active = binding;
    }

    pub(super) fn register(&self, Binding { id, chord }: Binding) -> bool {
        let modifiers = chord.modifiers | MOD_NOREPEAT;
        unsafe { RegisterHotKey(self.0.window, id, modifiers, chord.key) != 0 }
    }

    pub(super) fn unregister(&self, id: i32) {
        unsafe { UnregisterHotKey(self.0.window, id) };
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
