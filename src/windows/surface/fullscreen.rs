use super::{Display, Rect};
use std::cell::RefCell;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromWindow};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::BOOL;

pub(in crate::windows) const VISIBILITY_CHANGED: u32 = WM_APP + 2;
pub(in crate::windows) const PAUSE_CHECK_TIMER: usize = 9;

thread_local! {
    static EVENTS: RefCell<Events> = const { RefCell::new(Events {
        windows: Vec::new(),
        hooks: [null_mut(); 3],
    }) };
}

struct Events {
    windows: Vec<(HWND, HWND)>,
    hooks: [HWINEVENTHOOK; 3],
}

pub(in crate::windows) struct Watch(HWND);

impl Watch {
    pub fn new(window: HWND) -> Self {
        EVENTS.with_borrow_mut(|events| {
            if events.windows.is_empty() {
                events.hooks = [
                    EVENT_SYSTEM_FOREGROUND,
                    EVENT_OBJECT_LOCATIONCHANGE,
                    EVENT_OBJECT_HIDE,
                ]
                .map(|event| unsafe {
                    SetWinEventHook(
                        event,
                        event,
                        null_mut(),
                        Some(window_event),
                        0,
                        0,
                        WINEVENT_OUTOFCONTEXT,
                    )
                });
            }
            events.windows.push((window, null_mut()));
            if events.hooks.iter().any(|hook| hook.is_null()) {
                // Only poll if Windows could not supply the notifications.
                unsafe { SetTimer(window, PAUSE_CHECK_TIMER, 250, None) };
            }
        });
        Self(window)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        unsafe { KillTimer(self.0, PAUSE_CHECK_TIMER) };
        EVENTS.with_borrow_mut(|events| {
            events.windows.retain(|&(window, _)| window != self.0);
            if events.windows.is_empty() {
                for hook in events.hooks.into_iter().filter(|hook| !hook.is_null()) {
                    unsafe { UnhookWinEvent(hook) };
                }
                events.hooks = [null_mut(); 3];
            }
        });
    }
}

unsafe extern "system" fn window_event(
    _: HWINEVENTHOOK,
    event: u32,
    window: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    let foreground_event = event == EVENT_SYSTEM_FOREGROUND;
    if !foreground_event && (object != OBJID_WINDOW || child != 0 || window.is_null()) {
        return;
    }
    let foreground = foreground_event || window == unsafe { GetForegroundWindow() };
    let _ = EVENTS.try_with(|events| {
        let Ok(events) = events.try_borrow() else {
            return;
        };
        for &(target, tracked) in &events.windows {
            if foreground || window == tracked {
                unsafe { PostMessageW(target, VISIBILITY_CHANGED, 0, 0) };
            }
        }
    });
}

pub(in crate::windows) fn tracked_window(
    window: HWND,
    display: Option<&Display>,
    previous: HWND,
    new_display: bool,
) -> HWND {
    let foreground = unsafe { GetForegroundWindow() };
    let fullscreen = display.map_or(null_mut(), |display| {
        if fullscreen_window(foreground, display.bounds) {
            foreground
        } else if unsafe { MonitorFromWindow(foreground, MONITOR_DEFAULTTONULL) } == display.monitor
        {
            null_mut()
        } else if fullscreen_window(previous, display.bounds) {
            previous
        } else if new_display || !previous.is_null() {
            fullscreen_on_display(display.bounds)
        } else {
            null_mut()
        }
    });
    EVENTS.with_borrow_mut(|events| {
        if let Some((_, tracked)) = events.windows.iter_mut().find(|item| item.0 == window) {
            *tracked = fullscreen;
        }
    });
    fullscreen
}

pub(in crate::windows) fn show(window: HWND, visible: bool) -> Option<bool> {
    if visible == (unsafe { IsWindowVisible(window) } != 0) {
        return None;
    }
    let focus = unsafe { GetForegroundWindow() };
    unsafe { ShowWindow(window, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
    Some(focus == unsafe { GetForegroundWindow() })
}

fn covers_display(frame: RECT, display: Rect) -> bool {
    const TOLERANCE: i32 = 1;
    frame.left <= display.x + TOLERANCE
        && frame.top <= display.y + TOLERANCE
        && frame.right >= display.x + display.width - TOLERANCE
        && frame.bottom >= display.y + display.height - TOLERANCE
}

fn fullscreen_window(window: HWND, display: Rect) -> bool {
    visible_frame(window).is_some_and(|frame| fullscreen_frame(window, frame, display))
}

fn fullscreen_frame(window: HWND, frame: RECT, display: Rect) -> bool {
    covers_display(frame, display)
        && unsafe {
            IsZoomed(window) == 0
                || GetWindowLongW(window, GWL_STYLE) as u32 & WS_CAPTION != WS_CAPTION
        }
}

fn fullscreen_on_display(display: Rect) -> HWND {
    struct Search {
        display: Rect,
        found: HWND,
    }
    unsafe extern "system" fn top_at_center(window: HWND, search: LPARAM) -> BOOL {
        let search = unsafe { &mut *(search as *mut Search) };
        let area = search.display;
        let (x, y) = (area.x + area.width / 2, area.y + area.height / 2);
        if let Some(frame) = visible_frame(window)
            && frame.left <= x
            && x < frame.right
            && frame.top <= y
            && y < frame.bottom
        {
            if fullscreen_frame(window, frame, area) {
                search.found = window;
            }
            return 0;
        }
        1
    }
    // The first visible foreign window at the center wins. Ignore fullscreen
    // windows already behind a normal app on that display.
    let mut search = Search {
        display,
        found: null_mut(),
    };
    unsafe {
        EnumWindows(
            Some(top_at_center),
            std::ptr::from_mut(&mut search) as LPARAM,
        )
    };
    search.found
}

fn visible_frame(window: HWND) -> Option<RECT> {
    unsafe {
        if window.is_null()
            || window == GetShellWindow()
            || window == GetDesktopWindow()
            || IsWindowVisible(window) == 0
            || IsIconic(window) != 0
        {
            return None;
        }
        let mut process = 0;
        GetWindowThreadProcessId(window, &mut process);
        if process == std::process::id() {
            return None;
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED as u32,
            std::ptr::from_mut(&mut cloaked).cast(),
            size_of::<u32>() as u32,
        ) >= 0
            && cloaked != 0
        {
            return None;
        }
        let mut class = [0u16; 32];
        let len = GetClassNameW(window, class.as_mut_ptr(), class.len() as i32);
        if len > 0
            && matches!(
                String::from_utf16_lossy(&class[..len as usize]).as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            )
        {
            return None;
        }
        let mut frame = RECT::default();
        if DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            std::ptr::from_mut(&mut frame).cast(),
            size_of::<RECT>() as u32,
        ) < 0
            && GetWindowRect(window, &mut frame) == 0
        {
            return None;
        }
        Some(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fullscreen_matches_the_monitor_and_not_its_work_area() {
        let display = Rect {
            x: -1920,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let frame = super::super::rect(display);
        assert!(covers_display(frame, display));
        assert!(!covers_display(
            RECT {
                bottom: 1032,
                ..frame
            },
            display
        ));
        assert!(!covers_display(frame, Rect { x: 0, ..display }));
    }
}
