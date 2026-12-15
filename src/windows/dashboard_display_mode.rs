use crate::desktop_locale::Text;
use eframe::egui::{ViewportBuilder, WindowLevel};
use serde::{Deserialize, Serialize};
use std::ptr;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumThreadWindows, GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW, GetWindowTextW,
    GetWindowThreadProcessId, HTBORDER, HTCAPTION, SC_MAXIMIZE, SC_MOVE, SendMessageW, WM_APP,
    WM_NCDESTROY, WM_NCHITTEST, WM_SYSCOMMAND, WS_EX_TOPMOST, WS_MAXIMIZEBOX, WS_THICKFRAME,
};

pub(super) const TITLE: &str = "Token Monitor Rust Dashboard";
const MOVE_LOCK_ID: usize = 1;
const MOVE_LOCK_PROBE: u32 = WM_APP + 0x317;
const MOVE_LOCK_ACK: LRESULT = 0x544d;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Mode {
    Floating,
    Desktop,
    #[default]
    #[serde(other)]
    Normal,
}

impl Mode {
    pub(super) const ALL: [Self; 3] = [Self::Floating, Self::Normal, Self::Desktop];

    pub(super) fn label(self) -> Text {
        match self {
            Self::Normal => Text::DashboardNormalWindow,
            Self::Floating => Text::DashboardFloatingWindow,
            Self::Desktop => Text::DashboardDesktopPinned,
        }
    }

    pub(super) fn apply(self, builder: ViewportBuilder) -> ViewportBuilder {
        let level = if self == Self::Floating {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        };
        builder
            .with_window_level(level)
            .with_resizable(self.can_maximize())
    }

    pub(super) fn can_maximize(self) -> bool {
        self != Self::Desktop
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(super) struct Presentation {
    mode: Mode,
    topmost: bool,
    resizable: bool,
    maximizable: bool,
    move_locked: bool,
}

impl Presentation {
    pub(super) fn applied(self) -> bool {
        self.topmost == (self.mode == Mode::Floating)
            && self.resizable == (self.mode != Mode::Desktop)
            && self.maximizable == self.mode.can_maximize()
            && self.move_locked == (self.mode == Mode::Desktop)
    }
}

#[derive(Default)]
pub(super) struct Native {
    locked: Option<HWND>,
}

impl Native {
    pub(super) fn locked(&self) -> bool {
        self.locked.is_some()
    }

    pub(super) fn sync(&mut self, mode: Mode, root: HWND, observe: bool) -> Option<Presentation> {
        if mode != Mode::Desktop {
            self.clear();
            if !observe {
                return None;
            }
        }
        self.locked = self.locked.filter(|&window| is_dashboard(window));
        let window = self.locked.or_else(|| find(root))?;
        // Discovery is limited to this thread, so the subclass is always installed
        // and removed by the window's own UI thread.
        if mode == Mode::Desktop
            && self.locked != Some(window)
            && unsafe { SetWindowSubclass(window, Some(move_lock), MOVE_LOCK_ID, 0) != 0 }
        {
            self.locked = Some(window);
        }
        observe.then(|| unsafe {
            let style = GetWindowLongPtrW(window, GWL_STYLE);
            Presentation {
                mode,
                topmost: GetWindowLongPtrW(window, GWL_EXSTYLE) & WS_EX_TOPMOST as isize != 0,
                resizable: style & WS_THICKFRAME as isize != 0,
                maximizable: style & WS_MAXIMIZEBOX as isize != 0,
                move_locked: SendMessageW(window, MOVE_LOCK_PROBE, 0, 0) == MOVE_LOCK_ACK,
            }
        })
    }

    pub(super) fn clear(&mut self) {
        if let Some(window) = self.locked.take().filter(|&window| is_dashboard(window)) {
            // The subclass belongs to this window and callback, and WM_NCDESTROY
            // also removes it if the OS has already closed the viewport.
            unsafe { RemoveWindowSubclass(window, Some(move_lock), MOVE_LOCK_ID) };
        }
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        self.clear();
    }
}

pub(super) fn is_dashboard(window: HWND) -> bool {
    let on_this_thread =
        unsafe { GetWindowThreadProcessId(window, ptr::null_mut()) == GetCurrentThreadId() };
    if !on_this_thread {
        return false;
    }
    let mut title = [0u16; 48];
    let length = unsafe { GetWindowTextW(window, title.as_mut_ptr(), title.len() as i32) };
    length > 0
        && title[..length as usize]
            .iter()
            .copied()
            .eq(TITLE.encode_utf16())
}

pub(super) fn find(root: HWND) -> Option<HWND> {
    struct Search {
        root: HWND,
        matched: HWND,
    }
    unsafe extern "system" fn visit(window: HWND, address: LPARAM) -> i32 {
        // EnumThreadWindows invokes this callback synchronously.
        let search = unsafe { &mut *(address as *mut Search) };
        if window != search.root && is_dashboard(window) {
            search.matched = window;
            0
        } else {
            1
        }
    }
    let mut search = Search {
        root,
        matched: ptr::null_mut(),
    };
    unsafe {
        EnumThreadWindows(
            GetCurrentThreadId(),
            Some(visit),
            &mut search as *mut Search as LPARAM,
        );
    }
    (!search.matched.is_null()).then_some(search.matched)
}

unsafe extern "system" fn move_lock(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    subclass: usize,
    _: usize,
) -> LRESULT {
    if message == MOVE_LOCK_PROBE {
        return MOVE_LOCK_ACK;
    }
    if is_pinned_command(message, wparam) {
        return 0;
    }
    if message == WM_NCDESTROY {
        unsafe { RemoveWindowSubclass(window, Some(move_lock), subclass) };
    }
    let result = unsafe { DefSubclassProc(window, message, wparam, lparam) };
    if message == WM_NCHITTEST && result == HTCAPTION as LRESULT {
        HTBORDER as LRESULT
    } else {
        result
    }
}

fn is_pinned_command(message: u32, wparam: WPARAM) -> bool {
    let command = (wparam & 0xfff0) as u32;
    message == WM_SYSCOMMAND && matches!(command, SC_MOVE | SC_MAXIMIZE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_keep_normal_as_the_default_and_only_pinned_blocks_moves() {
        for (mode, level, resizable) in [
            (Mode::Normal, WindowLevel::Normal, true),
            (Mode::Floating, WindowLevel::AlwaysOnTop, true),
            (Mode::Desktop, WindowLevel::Normal, false),
        ] {
            let builder = mode.apply(ViewportBuilder::default());
            assert_eq!(builder.window_level, Some(level));
            assert_eq!(builder.resizable, Some(resizable));
        }
        assert_eq!(
            serde_json::from_str::<Mode>(r#""unsupported""#).unwrap(),
            Mode::Normal
        );
        assert!(is_pinned_command(WM_SYSCOMMAND, SC_MOVE as WPARAM | 2));
        assert!(is_pinned_command(WM_SYSCOMMAND, SC_MAXIMIZE as WPARAM));
        assert!(!is_pinned_command(WM_SYSCOMMAND, 0xf060));
        assert!(!is_pinned_command(WM_NCHITTEST, SC_MOVE as WPARAM));
    }
}
