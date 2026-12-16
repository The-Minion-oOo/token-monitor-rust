use super::chrome::{client_hit_point, resize_hit_region};
use crate::desktop_locale::Text;
use eframe::egui::{Rect, ViewportBuilder, WindowLevel};
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::ptr;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DwmSetWindowAttribute,
};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumThreadWindows, GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW, GetWindowTextW,
    GetWindowThreadProcessId, HTBORDER, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, IsZoomed,
    SC_MAXIMIZE, SC_MOVE, SC_SIZE, SendMessageW, WM_APP, WM_NCDESTROY, WM_NCHITTEST, WM_SYSCOMMAND,
    WS_EX_TOPMOST, WS_MAXIMIZEBOX, WS_THICKFRAME,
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

    pub(super) fn apply(self, builder: ViewportBuilder) -> ViewportBuilder {
        let level = if self == Self::Floating {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        };
        builder
            .with_decorations(false)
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
    frame: Option<AttachedFrame>,
}

struct AttachedFrame {
    window: HWND,
    state: Box<Cell<Option<FrameState>>>,
}

#[derive(Clone, Copy)]
struct FrameState {
    mode: Mode,
    caption: Option<Caption>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Caption {
    width: i32,
    height: i32,
    dpi: u32,
    excluded: [[i32; 4]; 2],
}

impl Caption {
    pub(super) fn new(
        viewport: Rect,
        bottom: f32,
        excluded: [Rect; 2],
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
            .is_some_and(|frame| frame.state.get().is_none())
        {
            self.clear();
        }
        let window = if let Some(frame) = &self.frame {
            frame.state.set(Some(state));
            frame.window
        } else {
            let window = find(root)?;
            let state = Box::new(Cell::new(Some(state)));
            let data = (&raw const *state) as usize;
            // Discovery and installation run on the Dashboard's UI thread. The
            // callback is removed before dropping the boxed state.
            if unsafe { SetWindowSubclass(window, Some(window_frame), FRAME_ID, data) } != 0 {
                self.frame = Some(AttachedFrame { window, state });
                apply_window_corners(window);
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
    }
}

impl Drop for AttachedFrame {
    fn drop(&mut self) {
        if self.state.get().is_some() {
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

unsafe extern "system" fn window_frame(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    subclass: usize,
    data: usize,
) -> LRESULT {
    // AttachedFrame owns this value for the lifetime of the UI-thread callback.
    let state = unsafe { &*(data as *const Cell<Option<FrameState>>) };
    if message == WM_NCDESTROY {
        state.set(None);
        unsafe { RemoveWindowSubclass(window, Some(window_frame), subclass) };
        return unsafe { DefSubclassProc(window, message, wparam, lparam) };
    }
    let Some(FrameState { mode, caption }) = state.get() else {
        return unsafe { DefSubclassProc(window, message, wparam, lparam) };
    };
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

fn is_pinned_command(message: u32, wparam: WPARAM) -> bool {
    let command = (wparam & 0xfff0) as u32;
    message == WM_SYSCOMMAND && matches!(command, SC_MOVE | SC_SIZE | SC_MAXIMIZE)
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
