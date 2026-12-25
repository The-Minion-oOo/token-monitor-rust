use super::chrome::{client_hit_point, resize_hit_region};
use crate::desktop_locale::Text;
use eframe::egui::{Event, InputState, PointerButton, Rect, ViewportBuilder, WindowLevel};
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::ptr;
use std::sync::{Arc, Mutex};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DwmSetWindowAttribute,
};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_F4;
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumThreadWindows, GWL_EXSTYLE, GWL_STYLE, GetMessageExtraInfo, GetMessageTime,
    GetWindowLongPtrW, GetWindowTextW, GetWindowThreadProcessId, HTBORDER, HTBOTTOMRIGHT,
    HTCAPTION, HTCLIENT, HTLEFT, IsZoomed, PostMessageW, SC_MAXIMIZE, SC_MOVE, SC_SIZE,
    SIZE_MINIMIZED, STYLESTRUCT, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SendMessageW, SetWindowLongPtrW, SetWindowPos, WM_APP, WM_CANCELMODE,
    WM_CAPTURECHANGED, WM_CLOSE, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_NCDESTROY, WM_NCHITTEST, WM_SHOWWINDOW, WM_SIZE, WM_STYLECHANGING, WM_SYSCOMMAND,
    WM_SYSKEYDOWN, WS_EX_TOPMOST, WS_MAXIMIZEBOX, WS_SYSMENU, WS_THICKFRAME,
};

pub(super) const TITLE: &str = "Token Monitor Rust Dashboard";
const FRAME_ID: usize = 1;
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

    pub(super) fn level(self) -> WindowLevel {
        if self == Self::Floating {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        }
    }

    pub(super) fn apply(self, builder: ViewportBuilder) -> ViewportBuilder {
        builder
            .with_decorations(false)
            .with_window_level(self.level())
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
    frame: Option<AttachedFrame>,
    pointer: PointerTiming,
}

struct AttachedFrame {
    window: HWND,
    state: Box<FrameHook>,
}

struct FrameHook {
    config: Cell<Option<FrameState>>,
    pointer: PointerTiming,
}

#[derive(Clone, Copy)]
struct FrameState {
    mode: Mode,
    caption: Option<Caption>,
}

#[derive(Clone, Default)]
pub(super) struct PointerTiming(Arc<Mutex<MouseHistory>>);

#[derive(Clone, Copy, Default)]
pub(super) struct PointerFrame {
    pub(super) recent_release: Option<bool>,
    pub(super) restart_at: Option<usize>,
}

#[derive(Default)]
struct MouseHistory {
    position: Option<LPARAM>,
    down: bool,
    moved_at: Option<u32>,
    presses: u8,
    releases: u8,
    release_age: Option<u32>,
    interrupted: bool,
    mixed_touch: bool,
}

impl MouseHistory {
    fn press(&mut self) {
        self.presses = self.presses.saturating_add(1);
        self.down = true;
        self.moved_at = None;
    }

    fn moved(&mut self, position: LPARAM, time: u32) {
        if self.position.replace(position) != Some(position) && self.down {
            self.moved_at = Some(time);
        }
    }

    fn release(&mut self, time: u32) {
        self.releases = self.releases.saturating_add(1);
        self.release_age = if std::mem::take(&mut self.down) {
            self.moved_at.take().map(|at| time.wrapping_sub(at))
        } else {
            None
        };
    }

    fn interrupt(&mut self) {
        *self = Self {
            interrupted: true,
            ..Self::default()
        };
    }

    fn take(&mut self, events: &[Event], active_touch: bool) -> PointerFrame {
        let presses = std::mem::take(&mut self.presses);
        let releases = std::mem::take(&mut self.releases);
        let age = self.release_age.take();
        let interrupted = std::mem::take(&mut self.interrupted);
        let mixed_touch = self.mixed_touch
            || active_touch
            || events
                .iter()
                .any(|event| matches!(event, Event::Touch { .. }));
        self.mixed_touch = self.down && mixed_touch;
        if releases == 0 && !interrupted {
            return PointerFrame::default();
        }
        let mut last_press = None;
        let mut egui_releases = 0;
        for (index, event) in events.iter().enumerate() {
            match event {
                Event::PointerButton {
                    button: PointerButton::Primary,
                    pressed: true,
                    ..
                } => last_press = Some(index),
                Event::PointerButton {
                    button: PointerButton::Primary,
                    pressed: false,
                    ..
                } => egui_releases += 1,
                _ => (),
            }
        }
        // After a cancellation, only use a fresh press we can identify in the egui batch.
        let restart_at = interrupted.then(|| {
            if presses == 1 && !mixed_touch {
                last_press.unwrap_or(usize::MAX)
            } else {
                usize::MAX
            }
        });
        PointerFrame {
            recent_release: Some(
                releases == 1
                    && egui_releases == 1
                    && !mixed_touch
                    && restart_at != Some(usize::MAX)
                    && age.is_some_and(|ms| ms <= 55),
            ),
            restart_at,
        }
    }
}

impl PointerTiming {
    pub(super) fn take(&self, input: &InputState) -> PointerFrame {
        self.0
            .lock()
            .expect("Dashboard pointer timing")
            .take(&input.events, input.any_touches())
    }

    fn observe(&self, window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) {
        match message {
            WM_LBUTTONDOWN | WM_MOUSEMOVE | WM_LBUTTONUP => {
                // Windows also promotes some pen and touch input to mouse messages.
                if unsafe { GetMessageExtraInfo() } as u32 & 0xffff_ff00 == 0xff51_5700 {
                    return;
                }
                let mut mouse = self.0.lock().expect("Dashboard pointer timing");
                match message {
                    WM_LBUTTONDOWN => mouse.press(),
                    WM_MOUSEMOVE => mouse.moved(lparam, unsafe { GetMessageTime() } as u32),
                    _ => mouse.release(unsafe { GetMessageTime() } as u32),
                }
            }
            WM_CAPTURECHANGED if lparam as HWND != window => {
                let mut mouse = self.0.lock().expect("Dashboard pointer timing");
                // A normal button-up can release capture while Winit handles it.
                if mouse.down {
                    mouse.interrupt();
                }
            }
            WM_CANCELMODE | WM_KILLFOCUS | WM_NCDESTROY => self.interrupt(),
            WM_SIZE if wparam == SIZE_MINIMIZED as usize => self.interrupt(),
            WM_SHOWWINDOW if wparam == 0 => self.interrupt(),
            _ => (),
        }
    }

    fn interrupt(&self) {
        self.0.lock().expect("Dashboard pointer timing").interrupt();
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Caption {
    width: i32,
    height: i32,
    dpi: u32,
    excluded: [[i32; 4]; 3],
}

impl Caption {
    pub(super) fn new(
        viewport: Rect,
        bottom: f32,
        excluded: [Rect; 3],
        scale: f32,
        dpi: u32,
    ) -> Self {
        let px = |point: f32| (point * scale).round() as i32;
        Self {
            width: px(viewport.width()),
            height: px(bottom - viewport.top()),
            dpi,
            excluded: excluded.map(|rect| {
                [
                    ((rect.left() - viewport.left()) * scale).floor() as i32,
                    ((rect.top() - viewport.top()) * scale).floor() as i32,
                    ((rect.right() - viewport.left()) * scale).ceil() as i32,
                    ((rect.bottom() - viewport.top()) * scale).ceil() as i32,
                ]
            }),
        }
    }

    fn includes(self, x: i32, y: i32, width: i32, dpi: u32) -> bool {
        self.width.abs_diff(width) <= 1
            && self.dpi == dpi
            && y < self.height
            && !self.excluded.into_iter().any(|[left, top, right, bottom]| {
                (left..right).contains(&x) && (top..bottom).contains(&y)
            })
    }
}

impl Native {
    pub(super) fn pointer_timing(&self) -> PointerTiming {
        self.pointer.clone()
    }

    pub(super) fn attached(&self) -> bool {
        self.frame.is_some()
    }

    pub(super) fn sync(
        &mut self,
        mode: Mode,
        caption: Option<Caption>,
        root: HWND,
        observe: bool,
    ) -> Option<Presentation> {
        let state = FrameState { mode, caption };
        if self
            .frame
            .as_ref()
            .is_some_and(|frame| frame.state.config.get().is_none())
        {
            self.clear();
        }
        let window = if let Some(frame) = &self.frame {
            frame.state.config.set(Some(state));
            frame.window
        } else {
            let window = find(root)?;
            let state = Box::new(FrameHook {
                config: Cell::new(Some(state)),
                pointer: self.pointer_timing(),
            });
            let data = (&raw const *state) as usize;
            // Discovery and installation run on the Dashboard's UI thread. The
            // callback is removed before dropping the boxed state.
            if unsafe { SetWindowSubclass(window, Some(window_frame), FRAME_ID, data) } != 0 {
                self.frame = Some(AttachedFrame { window, state });
                apply_caption_style(window);
                apply_window_corners(window);
                super::chrome::set_icon(window);
            }
            window
        };
        (observe && self.attached()).then(|| unsafe {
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
        self.frame = None;
        self.pointer.interrupt();
    }
}

impl Drop for AttachedFrame {
    fn drop(&mut self) {
        if self.state.config.get().is_some() {
            unsafe { RemoveWindowSubclass(self.window, Some(window_frame), FRAME_ID) };
        }
    }
}

fn apply_window_corners(window: HWND) {
    for (attribute, value) in [
        (DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND as u32),
        (DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE),
    ] {
        unsafe { DwmSetWindowAttribute(window, attribute as u32, (&raw const value).cast(), 4) };
    }
}

fn apply_caption_style(window: HWND) {
    unsafe {
        let style = GetWindowLongPtrW(window, GWL_STYLE) as u32;
        let caption_style = without_system_caption(style);
        if caption_style == style {
            return;
        }
        SetWindowLongPtrW(window, GWL_STYLE, caption_style as i32 as isize);
        SetWindowPos(
            window,
            ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

const fn without_system_caption(style: u32) -> u32 {
    style & !WS_SYSMENU
}

fn is_keyboard_close(message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
    const ALT_HELD: LPARAM = 1 << 29;
    message == WM_SYSKEYDOWN && wparam == usize::from(VK_F4) && lparam & ALT_HELD != 0
}

pub(super) fn is_dashboard(window: HWND) -> bool {
    is_titled(window, TITLE)
}

fn is_titled(window: HWND, name: &str) -> bool {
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
            .eq(name.encode_utf16())
}

pub(super) fn find(root: HWND) -> Option<HWND> {
    find_titled(root, TITLE)
}

/// Another window of this app, by its title.
pub(super) fn find_titled(root: HWND, name: &'static str) -> Option<HWND> {
    struct Search {
        root: HWND,
        name: &'static str,
        matched: HWND,
    }
    unsafe extern "system" fn visit(window: HWND, address: LPARAM) -> i32 {
        // EnumThreadWindows invokes this callback synchronously.
        let search = unsafe { &mut *(address as *mut Search) };
        if window != search.root && is_titled(window, search.name) {
            search.matched = window;
            0
        } else {
            1
        }
    }
    let mut search = Search {
        root,
        name,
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

unsafe extern "system" fn window_frame(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    subclass: usize,
    data: usize,
) -> LRESULT {
    // AttachedFrame owns this value for the lifetime of the UI-thread callback.
    let state = unsafe { &*(data as *const FrameHook) };
    state.pointer.observe(window, message, wparam, lparam);
    if message == WM_NCDESTROY {
        state.config.set(None);
        unsafe { RemoveWindowSubclass(window, Some(window_frame), subclass) };
        return unsafe { DefSubclassProc(window, message, wparam, lparam) };
    }
    let Some(FrameState { mode, caption }) = state.config.get() else {
        return unsafe { DefSubclassProc(window, message, wparam, lparam) };
    };
    if message == WM_STYLECHANGING && wparam as i32 == GWL_STYLE {
        let result = unsafe { DefSubclassProc(window, message, wparam, lparam) };
        // Winit rebuilds styles during display mode and fullscreen changes.
        if let Some(style) = unsafe { (lparam as *mut STYLESTRUCT).as_mut() } {
            style.styleNew = without_system_caption(style.styleNew);
        }
        return result;
    }
    if is_keyboard_close(message, wparam, lparam)
        && (lparam & (1 << 30) != 0 || unsafe { PostMessageW(window, WM_CLOSE, 0, 0) } != 0)
    {
        return 0;
    }
    if message == MOVE_LOCK_PROBE {
        return if mode == Mode::Desktop {
            MOVE_LOCK_ACK
        } else {
            0
        };
    }
    if mode == Mode::Desktop && is_pinned_command(message, wparam) {
        return 0;
    }
    if message == WM_NCHITTEST
        && let Some((POINT { x, y }, rect)) = client_hit_point(window, lparam)
    {
        let dpi = unsafe { GetDpiForWindow(window) };
        if mode != Mode::Desktop {
            if unsafe { IsZoomed(window) == 0 }
                && let Some(edge) = resize_hit_region(x, y, rect.right, rect.bottom, dpi.max(96))
            {
                return edge as LRESULT;
            }
            if caption.is_some_and(|caption| caption.includes(x, y, rect.right, dpi)) {
                return HTCAPTION as LRESULT;
            }
        }
        return HTCLIENT as LRESULT;
    }
    let result = unsafe { DefSubclassProc(window, message, wparam, lparam) };
    if mode == Mode::Desktop
        && message == WM_NCHITTEST
        && (result == HTCAPTION as LRESULT
            || (HTLEFT as LRESULT..=HTBOTTOMRIGHT as LRESULT).contains(&result))
    {
        HTBORDER as LRESULT
    } else {
        result
    }
}

pub(super) fn is_pinned_command(message: u32, wparam: WPARAM) -> bool {
    let command = (wparam & 0xfff0) as u32;
    message == WM_SYSCOMMAND && matches!(command, SC_MOVE | SC_SIZE | SC_MAXIMIZE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primary_release_uses_message_time_once_and_ignores_duplicate_moves() {
        let release = Event::PointerButton {
            pos: eframe::egui::Pos2::ZERO,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: eframe::egui::Modifiers::NONE,
        };
        for (elapsed, recent) in [(55, true), (56, false)] {
            let mut mouse = MouseHistory::default();
            mouse.press();
            mouse.moved(20, u32::MAX - 30);
            mouse.moved(20, 20);
            mouse.release((u32::MAX - 30).wrapping_add(elapsed));
            assert_eq!(
                mouse
                    .take(std::slice::from_ref(&release), false)
                    .recent_release,
                Some(recent)
            );
            assert_eq!(
                mouse
                    .take(std::slice::from_ref(&release), false)
                    .recent_release,
                None
            );
        }

        let mut mouse = MouseHistory::default();
        mouse.press();
        mouse.moved(25, 100);
        mouse.release(110);
        mouse.press();
        mouse.moved(30, 120);
        mouse.release(130);
        assert_eq!(
            mouse
                .take(std::slice::from_ref(&release), false)
                .recent_release,
            Some(false)
        );
    }

    #[test]
    fn losing_capture_cancels_a_held_press_and_preserves_an_observed_release() {
        let timing = PointerTiming::default();
        let window = 1usize as HWND;
        let release = Event::PointerButton {
            pos: eframe::egui::Pos2::ZERO,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: eframe::egui::Modifiers::NONE,
        };
        for released_first in [true, false] {
            {
                let mut mouse = timing.0.lock().unwrap();
                mouse.press();
                mouse.moved(10, 1);
                if released_first {
                    mouse.release(2);
                }
            }
            timing.observe(window, WM_CAPTURECHANGED, 0, 0);
            let frame = timing
                .0
                .lock()
                .unwrap()
                .take(std::slice::from_ref(&release), false);
            assert_eq!(frame.restart_at, (!released_first).then_some(usize::MAX));
            assert_eq!(frame.recent_release, Some(released_first));
        }
    }

    #[test]
    fn capture_loss_restarts_at_the_next_press_and_touch_disqualifies_later_release() {
        use eframe::egui::{Modifiers, Pos2, TouchDeviceId, TouchId, TouchPhase};

        let button = |pressed| Event::PointerButton {
            pos: Pos2::ZERO,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let mut mouse = MouseHistory::default();
        mouse.press();
        mouse.interrupt();
        mouse.press();
        mouse.moved(10, 50);
        mouse.release(60);
        let frame = mouse.take(
            &[Event::PointerMoved(Pos2::ZERO), button(true), button(false)],
            false,
        );
        assert_eq!(frame.restart_at, Some(1));
        assert_eq!(frame.recent_release, Some(true));

        mouse.press();
        mouse.moved(20, 100);
        let _ = mouse.take(
            &[Event::Touch {
                device_id: TouchDeviceId(1),
                id: TouchId(1),
                phase: TouchPhase::Move,
                pos: Pos2::ZERO,
                force: None,
            }],
            false,
        );
        mouse.release(110);
        assert_eq!(
            mouse.take(&[button(false)], false).recent_release,
            Some(false)
        );

        mouse.press();
        mouse.moved(30, 120);
        mouse.take(&[], true);
        mouse.release(130);
        assert_eq!(
            mouse.take(&[button(false)], false).recent_release,
            Some(false)
        );
    }

    #[test]
    fn dashboard_frame_keeps_native_sizing_and_handles_alt_f4() {
        let resize = WS_THICKFRAME | WS_MAXIMIZEBOX;
        assert_eq!(without_system_caption(resize | WS_SYSMENU), resize);
        assert_eq!(without_system_caption(resize), resize);
        assert!(is_keyboard_close(
            WM_SYSKEYDOWN,
            usize::from(VK_F4),
            1 << 29
        ));
        assert!(!is_keyboard_close(WM_SYSKEYDOWN, usize::from(VK_F4), 0));
        assert!(!is_keyboard_close(WM_SYSKEYDOWN, 0, 1 << 29));
    }

    #[test]
    fn modes_keep_normal_as_the_default_and_only_pinned_blocks_moves() {
        for (mode, level, resizable) in [
            (Mode::Normal, WindowLevel::Normal, true),
            (Mode::Floating, WindowLevel::AlwaysOnTop, true),
            (Mode::Desktop, WindowLevel::Normal, false),
        ] {
            let builder = mode.apply(ViewportBuilder::default());
            assert_eq!(builder.decorations, Some(false));
            assert_eq!(builder.window_level, Some(level));
            assert_eq!(builder.resizable, Some(resizable));
        }
        assert_eq!(
            serde_json::from_str::<Mode>(r#""unsupported""#).unwrap(),
            Mode::Normal
        );
        assert!(is_pinned_command(WM_SYSCOMMAND, SC_MOVE as WPARAM | 2));
        assert!(is_pinned_command(WM_SYSCOMMAND, SC_SIZE as WPARAM | 3));
        assert!(is_pinned_command(WM_SYSCOMMAND, SC_MAXIMIZE as WPARAM));
        assert!(!is_pinned_command(WM_SYSCOMMAND, 0xf060));
        assert!(!is_pinned_command(WM_NCHITTEST, SC_MOVE as WPARAM));
    }

    #[test]
    fn caption_keeps_scaled_control_groups_clickable_and_rejects_stale_geometry() {
        use eframe::egui::{pos2, vec2};

        let caption = Caption::new(
            Rect::from_min_size(pos2(0.0, 0.0), vec2(760.0, 640.0)),
            50.0,
            [
                Rect::from_min_max(pos2(46.0, 9.0), pos2(606.0, 41.0)),
                Rect::from_min_max(pos2(616.0, 12.0), pos2(738.0, 38.0)),
                Rect::from_min_max(pos2(40.0, 12.0), pos2(46.0, 38.0)),
            ],
            1.5,
            120,
        );
        assert!(caption.includes(35, 37, 1140, 120));
        assert!(!caption.includes(101, 34, 1140, 120));
        assert!(!caption.includes(924, 18, 1140, 120));
        assert!(caption.includes(951, 60, 1140, 120));
        assert!(!caption.includes(35, 76, 1140, 120));
        assert!(caption.includes(35, 37, 1141, 120));
        assert!(!caption.includes(35, 37, 1160, 120));
        assert!(!caption.includes(35, 37, 1140, 144));
    }
}
