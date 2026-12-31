//! What the dock and the bubble ask of Windows for their own small windows.

use super::{LAYOUT_CHANGED, Popup, fullscreen, popup_message, seen};
use crate::windows::native::NO_WINDOW;
use crate::windows::surface::shared::{Message, Rect};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ptr::null_mut;
use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateRoundRectRgn, DeleteObject, HDC, IntersectClipRect, RestoreDC, SaveDC, SetWindowRgn,
};
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::GetSystemMetricsForDpi;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetCapture, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT,
    TrackMouseEvent, VK_LBUTTON, VK_RBUTTON,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// The left button in the keys that come with a pointer move.
const LEFT_HELD: WPARAM = 1;

/// A window that draws itself and takes the pointer without the focus.
pub(in crate::windows) trait Handler: 'static {
    /// Returns whether it did something, so that Windows needn't.
    fn handle(&mut self, window: HWND, message: Message) -> bool;
}

impl<S: Handler> Popup<S> {
    /// `layered` is for a window with transparency. `capture` lets a tool that takes pictures
    /// find it.
    pub fn surface(
        class: &'static str,
        title: &str,
        layered: bool,
        capture: bool,
        state: S,
    ) -> Option<Self> {
        // A second window of this class waits until the first one has registered it.
        static KNOWN: Mutex<BTreeMap<&str, &OnceLock<bool>>> = Mutex::new(BTreeMap::new());
        let registered = *KNOWN
            .lock()
            .ok()?
            .entry(class)
            .or_insert_with(|| Box::leak(Box::default()));
        let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<_>>();
        let (name, title) = (wide(class), wide(title));
        let procedure = Some(window_proc::<S> as _);
        let popup = Self::open(
            registered,
            name.as_ptr(),
            title.as_ptr(),
            procedure,
            capture,
            state,
        )?;
        if layered {
            unsafe {
                let style = GetWindowLongPtrW(popup.window, GWL_EXSTYLE);
                SetWindowLongPtrW(popup.window, GWL_EXSTYLE, style | WS_EX_LAYERED as isize);
            }
        }
        Some(popup)
    }
}

unsafe extern "system" fn window_proc<S: Handler>(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let told = match message {
        LAYOUT_CHANGED => Some(Message::LayoutChanged),
        fullscreen::VISIBILITY_CHANGED => Some(Message::VisibilityChanged),
        WM_TIMER if wparam == fullscreen::PAUSE_CHECK_TIMER => Some(Message::VisibilityChanged),
        WM_TIMER => Some(Message::Timer(wparam)),
        WM_MOUSEMOVE => Some(Message::Moved {
            held: wparam & LEFT_HELD != 0,
        }),
        WM_MOUSELEAVE => Some(Message::Left),
        WM_MOUSEWHEEL => Some(Message::Wheel((wparam >> 16) as i16)),
        WM_LBUTTONDOWN => Some(Message::Pressed),
        WM_LBUTTONUP => Some(Message::Released),
        WM_CANCELMODE => Some(Message::Cancelled),
        WM_CAPTURECHANGED => Some(Message::PointerLost),
        WM_PAINT => Some(Message::Paint),
        WM_WTSSESSION_CHANGE | WM_POWERBROADCAST => seen::change(message, wparam, lparam),
        _ => None,
    };
    unsafe {
        popup_message::<S>(window, message, wparam, lparam, |state| {
            told.is_some_and(|told| state.handle(window, told))
        })
    }
}

pub(in crate::windows) fn set_timer(window: HWND, timer: usize, milliseconds: u32) {
    unsafe { SetTimer(window, timer, milliseconds, None) };
}

pub(in crate::windows) fn kill_timer(window: HWND, timer: usize) {
    unsafe { KillTimer(window, timer) };
}

/// One timer for all windows that look for the pointer. It runs as often as the one that needs
/// it most.
#[derive(Default)]
struct PointerCheck {
    timer: usize,
    every: u32,
    windows: Vec<(HWND, usize, u32)>,
}

thread_local! {
    static POINTER_CHECK: RefCell<PointerCheck> = RefCell::default();
}

/// Has a window look for the pointer again and again, `every` so many milliseconds, with this
/// `timer`. `None` ends it for this window.
pub(in crate::windows) fn check_pointer(window: HWND, timer: usize, every: Option<u32>) {
    POINTER_CHECK.with_borrow_mut(|check| {
        check.windows.retain(|(known, ..)| *known != window);
        check
            .windows
            .extend(every.map(|every| (window, timer, every)));
        let every = check.windows.iter().map(|(.., every)| *every).min();
        match every {
            None if check.timer != 0 => {
                unsafe { KillTimer(null_mut(), check.timer) };
                check.timer = 0;
            }
            Some(every) if check.timer == 0 || check.every != every => {
                let due = Some(pointer_due as _);
                check.timer = unsafe { SetTimer(null_mut(), check.timer, every, due) };
                check.every = every;
            }
            _ => (),
        }
    });
}

#[cfg(test)]
pub(in crate::windows) fn looks_for_pointer(window: HWND) -> bool {
    POINTER_CHECK.with_borrow(|check| check.windows.iter().any(|(known, ..)| *known == window))
}

unsafe extern "system" fn pointer_due(_: HWND, _: u32, _: usize, _: u32) {
    let windows = POINTER_CHECK.with_borrow(|check| check.windows.clone());
    for (window, timer, _) in windows {
        unsafe {
            if IsWindow(window) == 0 {
                check_pointer(window, timer, None);
            } else {
                SendMessageW(window, WM_TIMER, timer, 0);
            }
        }
    }
}

/// The window that has the focus, to see that showing another one doesn't take it.
pub(in crate::windows) fn focus() -> HWND {
    unsafe { GetForegroundWindow() }
}

/// Puts the window above the others without the focus.
pub(in crate::windows) fn raise(window: HWND) -> bool {
    let keep = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
    unsafe { SetWindowPos(window, HWND_TOPMOST, 0, 0, 0, 0, keep) != 0 }
}

/// Moves and sizes the window above the others without the focus.
pub(in crate::windows) fn place(window: HWND, at: Rect) -> bool {
    let [x, y, width, height] = at.values();
    unsafe { SetWindowPos(window, HWND_TOPMOST, x, y, width, height, SWP_NOACTIVATE) != 0 }
}

/// Cuts the corners off a window without transparency.
pub(in crate::windows) fn round(window: HWND, width: i32, height: i32, diameter: i32) {
    unsafe {
        let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, diameter, diameter);
        if !region.is_null() && SetWindowRgn(window, region, 1) == 0 {
            DeleteObject(region);
        }
    }
}

pub(in crate::windows) fn hide(window: HWND) {
    unsafe { ShowWindow(window, SW_HIDE) };
}

pub(in crate::windows) fn is_shown(window: HWND) -> bool {
    unsafe { IsWindowVisible(window) != 0 }
}

/// Keeps the pointer for this window while a button is held.
pub(in crate::windows) fn capture_pointer(window: HWND) {
    unsafe { SetCapture(window) };
}

/// Gives the pointer back, unless another window has it by now.
pub(in crate::windows) fn release_pointer(window: HWND) {
    if unsafe { GetCapture() } == window {
        unsafe { ReleaseCapture() };
    }
}

/// Asks for a message once the pointer leaves the window.
pub(in crate::windows) fn follow_pointer(window: HWND) -> bool {
    let mut track = TRACKMOUSEEVENT {
        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: window,
        dwHoverTime: 0,
    };
    unsafe { TrackMouseEvent(&mut track) != 0 }
}

/// Whether the main button of the mouse is down, also over other windows.
pub(in crate::windows) fn button_held() -> bool {
    let button = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } == 0 {
        VK_LBUTTON
    } else {
        VK_RBUTTON
    };
    unsafe { GetAsyncKeyState(i32::from(button)) < 0 }
}

/// How far the pointer moves before a press becomes a drag.
pub(in crate::windows) fn drag_distance(dpi: u32) -> (i32, i32) {
    let metric = |metric| unsafe { GetSystemMetricsForDpi(metric, dpi) }.max(3);
    (metric(SM_CXDRAG), metric(SM_CYDRAG))
}

/// Limits what is drawn until this is dropped.
pub(in crate::windows) struct Clip(HDC, i32);

pub(in crate::windows) fn clip(dc: HDC) -> Clip {
    Clip(dc, unsafe { SaveDC(dc) })
}

impl Clip {
    pub fn to(&self, area: RECT) {
        unsafe { IntersectClipRect(self.0, area.left, area.top, area.right, area.bottom) };
    }
}

impl Drop for Clip {
    fn drop(&mut self) {
        unsafe { RestoreDC(self.0, self.1) };
    }
}

pub(in crate::windows) fn is_none(window: HWND) -> bool {
    window == NO_WINDOW
}
