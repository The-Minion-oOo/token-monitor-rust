//! Keep a floating widget above an overlapping taskbar without taking focus.

use super::fullscreen::{self, Watch};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

pub(in crate::windows) const TIMER: usize = 21;
const SUBCLASS: usize = 21;

pub(in crate::windows) struct Above {
    window: HWND,
    _events: Watch,
}

impl Above {
    pub fn open(window: HWND) -> Option<Self> {
        if unsafe { SetWindowSubclass(window, Some(window_proc), SUBCLASS, 0) } == 0 {
            return None;
        }
        let events = Watch::new(window);
        nudge(window);
        Some(Self {
            window,
            _events: events,
        })
    }

    pub fn window(&self) -> HWND {
        self.window
    }
}

impl Drop for Above {
    fn drop(&mut self) {
        unsafe {
            KillTimer(self.window, TIMER);
            RemoveWindowSubclass(self.window, Some(window_proc), SUBCLASS);
        }
    }
}

fn intersect(a: RECT, b: RECT) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

fn overlapping(window: HWND) -> Vec<HWND> {
    let mut bounds = RECT::default();
    unsafe {
        if IsWindowVisible(window) == 0
            || IsIconic(window) != 0
            || GetWindowLongPtrW(window, GWL_EXSTYLE) & WS_EX_TOPMOST as isize == 0
            || GetWindowRect(window, &mut bounds) == 0
        {
            return Vec::new();
        }
        let first = FindWindowW(w!("Shell_TrayWnd"), null_mut());
        let mut secondary = null_mut();
        let others = std::iter::from_fn(|| {
            secondary = FindWindowExW(
                null_mut(),
                secondary,
                w!("Shell_SecondaryTrayWnd"),
                null_mut(),
            );
            (!secondary.is_null()).then_some(secondary)
        });
        std::iter::once(first)
            .chain(others)
            .filter(|&bar| {
                let mut rect = RECT::default();
                !bar.is_null()
                    && IsWindowVisible(bar) != 0
                    && GetWindowRect(bar, &mut rect) != 0
                    && intersect(bounds, rect)
            })
            .collect()
    }
}

fn raise(window: HWND, taskbars: &[HWND]) {
    if taskbars.is_empty() {
        return;
    }
    unsafe {
        let mut above = GetWindow(window, GW_HWNDPREV);
        while !above.is_null() {
            if taskbars.contains(&above) {
                SetWindowPos(
                    window,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER,
                );
                break;
            }
            above = GetWindow(above, GW_HWNDPREV);
        }
    }
}

pub(in crate::windows) fn nudge(window: HWND) {
    let taskbars = overlapping(window);
    raise(window, &taskbars);
    if !taskbars.is_empty() {
        // The shell can raise the taskbar shortly after reporting foreground activation.
        unsafe { SetTimer(window, TIMER, 225, None) };
    }
}

pub(in crate::windows) fn settled(window: HWND) {
    unsafe { KillTimer(window, TIMER) };
    raise(window, &overlapping(window));
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    subclass: usize,
    _: usize,
) -> LRESULT {
    if message == WM_TIMER && wparam == TIMER {
        settled(window);
        return 0;
    }
    let moved = message == WM_WINDOWPOSCHANGED && !((lparam as *const WINDOWPOS).is_null()) && {
        let pos = unsafe { &*(lparam as *const WINDOWPOS) };
        pos.flags & (SWP_NOMOVE | SWP_NOSIZE) != (SWP_NOMOVE | SWP_NOSIZE)
    };
    if message == WM_NCDESTROY {
        unsafe {
            KillTimer(window, TIMER);
            RemoveWindowSubclass(window, Some(window_proc), subclass);
        }
    }
    let result = unsafe { DefSubclassProc(window, message, wparam, lparam) };
    if moved
        || matches!(
            message,
            fullscreen::VISIBILITY_CHANGED | WM_SHOWWINDOW | WM_ACTIVATE
        )
        || (message == WM_TIMER && wparam == fullscreen::PAUSE_CHECK_TIMER)
    {
        nudge(window);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_widget_at_the_work_area_edge_does_not_overlap_the_taskbar() {
        let bar = RECT {
            left: -800,
            top: 560,
            right: 0,
            bottom: 600,
        };
        let clear = RECT {
            left: -60,
            top: 500,
            right: 0,
            bottom: 560,
        };
        let overlapping = RECT {
            top: 530,
            bottom: 590,
            ..clear
        };
        assert!(!intersect(bar, clear));
        assert!(intersect(bar, overlapping));
    }
}
