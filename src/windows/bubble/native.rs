use super::{Layout, Position, Readout, dimensions, placement};
use crate::windows::{
    BenchmarkEvent,
    appearance::Palette,
    compact_tokens, emit_benchmark,
    surface::{
        Display, Font, LAYOUT_CHANGED, Popup, Rect, cursor, displays, fill, invalidate, paint,
        popup_message, px, rect, select_display, text,
    },
};
use std::cell::Cell;
use std::ptr::null_mut;
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateRoundRectRgn, DeleteObject, HDC, MONITOR_DEFAULTTONULL, MonitorFromWindow, SetBkMode,
    SetWindowRgn, TRANSPARENT,
};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetCapture, ReleaseCapture, SetCapture, VK_LBUTTON, VK_RBUTTON,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::BOOL;
use windows_sys::w;

const VISIBILITY_CHANGED: u32 = WM_APP + 2;
const DRAG_TIMER: usize = 1;
const FALLBACK_VISIBILITY_TIMER: usize = 2;

thread_local! {
    static BUBBLE: Cell<HWND> = const { Cell::new(null_mut()) };
    static FULLSCREEN: Cell<HWND> = const { Cell::new(null_mut()) };
}

struct ForegroundEvents([HWINEVENTHOOK; 3]);

impl ForegroundEvents {
    fn watch(window: HWND) -> Self {
        BUBBLE.set(window);
        let hooks = [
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
        if hooks.iter().any(|hook| hook.is_null()) {
            // Use a timer only on systems where foreground notifications cannot be set up.
            unsafe { SetTimer(window, FALLBACK_VISIBILITY_TIMER, 250, None) };
        }
        Self(hooks)
    }
}

impl Drop for ForegroundEvents {
    fn drop(&mut self) {
        BUBBLE.set(null_mut());
        FULLSCREEN.set(null_mut());
        for hook in self.0.into_iter().filter(|hook| !hook.is_null()) {
            unsafe { UnhookWinEvent(hook) };
        }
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
    if event == EVENT_SYSTEM_FOREGROUND
        || (object == OBJID_WINDOW
            && child == 0
            && !window.is_null()
            && (window == FULLSCREEN.get() || window == unsafe { GetForegroundWindow() }))
    {
        let bubble = BUBBLE.get();
        if !bubble.is_null() {
            unsafe { PostMessageW(bubble, VISIBILITY_CHANGED, 0, 0) };
        }
    }
}

pub(super) struct Window {
    _events: ForegroundEvents,
    popup: Popup<State>,
}

#[derive(Clone, Copy)]
struct Press {
    start: POINT,
    offset: POINT,
    moving: bool,
}

struct State {
    layout: Layout,
    data: Option<Readout>,
    displays: Vec<Display>,
    target: Option<usize>,
    bounds: Option<Rect>,
    dpi: u32,
    fullscreen: HWND,
    press: Option<Press>,
    action: Box<dyn Fn(Option<Position>)>,
    benchmark: bool,
}

impl Window {
    pub(super) fn new(
        benchmark: bool,
        action: impl Fn(Option<Position>) + 'static,
    ) -> Option<Self> {
        static REGISTERED: OnceLock<bool> = OnceLock::new();
        let capture =
            benchmark && std::env::var_os("TOKEN_MONITOR_BENCHMARK_BUBBLE_CAPTURE").is_some();
        let popup = Popup::open(
            &REGISTERED,
            w!("TokenMonitorRustBubble"),
            w!("Token Monitor Floating Bubble"),
            Some(window_proc),
            capture,
            State {
                layout: Layout::default(),
                data: None,
                displays: displays(),
                target: None,
                bounds: None,
                dpi: 96,
                fullscreen: null_mut(),
                press: None,
                action: Box::new(action),
                benchmark,
            },
        )?;
        let events = ForegroundEvents::watch(popup.window);
        Some(Self {
            _events: events,
            popup,
        })
    }

    pub(super) fn update(&mut self, layout: &Layout, data: Readout) {
        let window = self.popup.window;
        let mut state = self.popup.state.borrow_mut();
        let needs_placement = state.layout != *layout || state.data.is_none();
        if state.data.as_ref() != Some(&data) {
            if state.benchmark {
                emit_benchmark(BenchmarkEvent::BubbleReadout {
                    show_tokens: layout.show_tokens,
                    tokens: data.tokens,
                });
            }
            state.data = Some(data);
            invalidate(window);
        }
        if needs_placement {
            state.restore(window, layout);
        }
    }

    pub(super) fn restore(&mut self, layout: &Layout) {
        self.popup
            .state
            .borrow_mut()
            .restore(self.popup.window, layout);
    }
}

impl State {
    fn restore(&mut self, window: HWND, layout: &Layout) {
        self.layout.clone_from(layout);
        self.release_pointer(window);
        self.reflow(window);
    }

    fn reflow(&mut self, window: HWND) {
        let saved = self.layout.position.as_ref();
        let target_id = saved.map(|position| position.display.as_str());
        let Some(display) = select_display(&self.displays, target_id) else {
            self.target = None;
            self.bounds = None;
            unsafe { ShowWindow(window, SW_HIDE) };
            return;
        };
        self.dpi = dpi(window);
        let position = saved.filter(|position| display.matches(&position.display));
        let bounds = placement(display.work, self.dpi, self.layout.show_tokens, position);
        let target = self
            .displays
            .iter()
            .position(|item| std::ptr::eq(item, display))
            .unwrap();
        self.place(window, target, bounds);
        self.record_placement();
    }

    fn place(&mut self, window: HWND, target: usize, bounds: Rect) {
        let target_changed = self.target != Some(target);
        self.target = Some(target);
        let resized = self
            .bounds
            .is_none_or(|old| old.width != bounds.width || old.height != bounds.height);
        if self.bounds != Some(bounds) || target_changed {
            let placed = unsafe {
                SetWindowPos(
                    window,
                    HWND_TOPMOST,
                    bounds.x,
                    bounds.y,
                    bounds.width,
                    bounds.height,
                    SWP_NOACTIVATE,
                )
            };
            if placed == 0 {
                self.target = None;
                self.bounds = None;
                unsafe { ShowWindow(window, SW_HIDE) };
                return;
            }
            self.bounds = Some(bounds);
            if resized {
                let diameter = px(if self.layout.show_tokens { 13 } else { 18 }, self.dpi)
                    .min(bounds.width.min(bounds.height));
                let region = unsafe {
                    CreateRoundRectRgn(
                        0,
                        0,
                        bounds.width + 1,
                        bounds.height + 1,
                        diameter,
                        diameter,
                    )
                };
                if !region.is_null() && unsafe { SetWindowRgn(window, region, 1) } == 0 {
                    unsafe { DeleteObject(region) };
                }
                invalidate(window);
            }
        }
        if target_changed {
            self.sync_visibility(window, true);
        }
    }

    fn sync_visibility(&mut self, window: HWND, new_display: bool) {
        let foreground = unsafe { GetForegroundWindow() };
        let previous = self.fullscreen;
        self.fullscreen = self.target.map_or(null_mut(), |target| {
            let display = &self.displays[target];
            if fullscreen_window(foreground, display.bounds) {
                foreground
            } else if unsafe { MonitorFromWindow(foreground, MONITOR_DEFAULTTONULL) }
                == display.monitor
            {
                null_mut()
            } else if fullscreen_window(previous, display.bounds) {
                previous
            } else if new_display {
                fullscreen_on_display(display.bounds)
            } else {
                null_mut()
            }
        });
        FULLSCREEN.set(self.fullscreen);
        let suppressed = !self.fullscreen.is_null();
        let show = self.bounds.is_some() && !suppressed;
        let changed = show != (unsafe { IsWindowVisible(window) } != 0);
        if changed {
            let focus = unsafe { GetForegroundWindow() };
            unsafe { ShowWindow(window, if show { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
            if self.benchmark {
                emit_benchmark(BenchmarkEvent::BubbleVisibility {
                    visible: show,
                    fullscreen: suppressed,
                    focus_preserved: focus == unsafe { GetForegroundWindow() },
                });
            }
        }
        if suppressed && previous.is_null() && self.press.is_some() {
            self.release_pointer(window);
            self.reflow(window);
        }
    }

    fn down(&mut self, window: HWND) {
        if let (Some(at), Some(bounds)) = (cursor(), self.bounds) {
            self.press = Some(Press {
                start: at,
                offset: POINT {
                    x: at.x - bounds.x,
                    y: at.y - bounds.y,
                },
                moving: false,
            });
            unsafe {
                SetCapture(window);
                // A background HWND is only guaranteed capture while the cursor is over it.
                SetTimer(window, DRAG_TIMER, 16, None);
            }
        }
    }

    fn motion(&mut self, window: HWND) {
        let (Some(at), Some(mut press)) = (cursor(), self.press) else {
            return;
        };
        if !press.moving {
            let threshold_x = unsafe { GetSystemMetricsForDpi(SM_CXDRAG, self.dpi) }.max(3);
            let threshold_y = unsafe { GetSystemMetricsForDpi(SM_CYDRAG, self.dpi) }.max(3);
            if (at.x - press.start.x).abs() < threshold_x
                && (at.y - press.start.y).abs() < threshold_y
            {
                return;
            }
            press.moving = true;
            self.press = Some(press);
        }
        let target = self
            .displays
            .iter()
            .position(|display| display.bounds.contains(at.x, at.y))
            .or(self.target);
        if let Some(target) = target {
            let work = self.displays[target].work;
            self.dpi = dpi(window);
            let (width, height) = dimensions(work, self.dpi, self.layout.show_tokens);
            let bounds = Rect {
                x: (at.x - press.offset.x.min(width - 1))
                    .clamp(work.x, work.x + work.width - width),
                y: (at.y - press.offset.y.min(height - 1))
                    .clamp(work.y, work.y + work.height - height),
                width,
                height,
            };
            self.place(window, target, bounds);
        }
    }

    fn release_pointer(&mut self, window: HWND) {
        self.press = None;
        unsafe {
            KillTimer(window, DRAG_TIMER);
            if GetCapture() == window {
                ReleaseCapture();
            }
        }
    }

    fn up(&mut self, window: HWND) {
        self.motion(window);
        let Some(press) = self.press else { return };
        self.release_pointer(window);
        let (Some(bounds), Some(target)) = (self.bounds, self.target) else {
            return;
        };
        if press.moving {
            let display = &self.displays[target];
            let position =
                Position::from_bounds(display.preferred_id().to_owned(), display.work, bounds);
            self.layout.position = Some(position.clone());
            self.record_placement();
            (self.action)(Some(position));
        } else if cursor().is_some_and(|at| bounds.contains(at.x, at.y)) {
            if self.benchmark {
                emit_benchmark(BenchmarkEvent::BubbleOpened);
            }
            (self.action)(None);
        }
    }

    fn record_placement(&self) {
        if self.benchmark
            && let (Some(bounds), Some(target)) = (self.bounds, self.target)
        {
            let display = &self.displays[target];
            emit_benchmark(BenchmarkEvent::BubblePlacement {
                bounds: bounds.values(),
                work_area: display.work.values(),
                displays: self.displays.len(),
                primary: display.primary,
                dpi: self.dpi,
            });
        }
    }
}

fn dpi(window: HWND) -> u32 {
    match unsafe { GetDpiForWindow(window) } {
        0 => 96,
        value => value,
    }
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

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        popup_message::<State>(window, message, wparam, lparam, |state| {
            match message {
                LAYOUT_CHANGED => {
                    // The pointer stays anchored when a drag crosses a DPI boundary.
                    state.displays = displays();
                    state.target = None;
                    if state.press.is_some_and(|press| press.moving) {
                        state.motion(window);
                    } else {
                        state.reflow(window);
                    }
                }
                VISIBILITY_CHANGED => state.sync_visibility(window, false),
                WM_TIMER if wparam == FALLBACK_VISIBILITY_TIMER => {
                    state.sync_visibility(window, false)
                }
                WM_TIMER if wparam == DRAG_TIMER => {
                    let button = if GetSystemMetrics(SM_SWAPBUTTON) == 0 {
                        VK_LBUTTON
                    } else {
                        VK_RBUTTON
                    };
                    if GetAsyncKeyState(i32::from(button)) < 0 {
                        state.motion(window);
                    } else {
                        state.up(window);
                    }
                }
                WM_LBUTTONDOWN => state.down(window),
                WM_MOUSEMOVE => state.motion(window),
                WM_LBUTTONUP => state.up(window),
                WM_CANCELMODE => {
                    state.release_pointer(window);
                    state.reflow(window);
                }
                WM_CAPTURECHANGED if state.press.is_some() => {
                    state.release_pointer(window);
                    state.reflow(window);
                }
                WM_PAINT => paint(window, |dc| {
                    if let (Some(bounds), Some(data)) = (state.bounds, &state.data) {
                        draw(
                            dc,
                            bounds.width,
                            bounds.height,
                            state.dpi,
                            state.layout.show_tokens,
                            data,
                        );
                    }
                }),
                _ => return false,
            }
            true
        })
    }
}

fn draw(dc: HDC, width: i32, height: i32, dpi: u32, show_tokens: bool, data: &Readout) {
    let palette = Palette::for_dark(data.dark);
    let scale = |size| px(size, dpi);
    let bounds = Rect {
        x: 0,
        y: 0,
        width,
        height,
    };
    fill(dc, rect(bounds), palette.card);
    let icon_x = scale(4);
    let baseline = height / 2 + scale(5);
    for (column, bar) in [5, 8, 11].into_iter().enumerate() {
        let left = icon_x + scale(column as i32 * 4);
        fill(
            dc,
            RECT {
                left,
                top: baseline - scale(bar),
                right: left + scale(2),
                bottom: baseline,
            },
            palette.accent,
        );
    }
    if show_tokens && width > scale(28) {
        let label = data.tokens.map_or_else(|| "—".into(), compact_tokens);
        unsafe { SetBkMode(dc, TRANSPARENT as i32) };
        text(
            dc,
            &Font::new(scale(13), 600),
            RECT {
                left: scale(20),
                right: width - scale(6),
                top: 0,
                bottom: height,
            },
            &label,
            palette.accent,
            true,
        );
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
        let frame = rect(display);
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
