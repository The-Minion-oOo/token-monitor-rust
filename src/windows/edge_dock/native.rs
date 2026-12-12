use super::{
    Card, Layout, Readouts, display_id,
    geometry::{Geometry, Rect, px},
};
use crate::windows::{BenchmarkEvent, appearance::Palette, emit_benchmark};
use eframe::egui::Color32;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use std::time::Instant;
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::BOOL;
use windows_sys::w;

const CLASS: windows_sys::core::PCWSTR = w!("TokenMonitorRustEdgeDock");
const TITLE: windows_sys::core::PCWSTR = w!("Token Monitor Edge Dock");
const LAYOUT_CHANGED: u32 = WM_APP + 1;
const REVEAL: usize = 1;
const HIDE: usize = 2;
const REVEAL_MS: u32 = 140;
const HIDE_MS: u32 = 320;

#[derive(Debug)]
pub(super) struct Display {
    name: String,
    ids: BTreeSet<String>,
    primary: bool,
    work: Rect,
}

impl Display {
    pub fn matches(&self, stored: &str) -> bool {
        self.name.eq_ignore_ascii_case(stored)
            || self.ids.iter().any(|id| id.eq_ignore_ascii_case(stored))
    }

    pub fn preferred_id(&self) -> &str {
        self.ids.first().map_or(&self.name, String::as_str)
    }

    pub fn label(&self) -> String {
        let name = self
            .name
            .rsplit_once("DISPLAY")
            .map_or(self.name.as_str(), |(_, id)| id);
        format!(
            "Display {name}{}",
            if self.primary { " (primary)" } else { "" }
        )
    }
}

pub(super) fn displays() -> Vec<Display> {
    unsafe extern "system" fn append(
        monitor: HMONITOR,
        _: HDC,
        _: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let list = unsafe { &mut *(data as *mut Vec<Display>) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo) } != 0 {
            let work = info.monitorInfo.rcWork;
            if work.right > work.left && work.bottom > work.top {
                let name = display_id::wide_name(&info.szDevice);
                list.push(Display {
                    ids: BTreeSet::new(),
                    name,
                    primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                    work: Rect {
                        x: work.left,
                        y: work.top,
                        width: work.right - work.left,
                        height: work.bottom - work.top,
                    },
                });
            }
        }
        1
    }
    let mut list: Vec<Display> = Vec::new();
    // Enumeration is synchronous, and owns this mutable access until it returns.
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(append),
            std::ptr::from_mut(&mut list) as LPARAM,
        )
    };
    let mut targets = display_id::active_targets();
    for display in &mut list {
        if let Some(ids) = targets.remove(&display.name) {
            display.ids = ids;
        }
    }
    list.sort_unstable_by_key(|display| (!display.primary, display.work.x, display.work.y));
    list
}

fn select_display<'a>(list: &'a [Display], target: Option<&str>) -> Option<&'a Display> {
    list.iter()
        .find(|item| target.is_some_and(|target| item.matches(target)))
        .or_else(|| list.iter().find(|item| item.primary))
        .or_else(|| list.first())
}

pub(super) struct Window {
    window: HWND,
    state: Box<RefCell<State>>,
}

struct State {
    layout: Layout,
    data: Option<Readouts>,
    geometry: Option<Geometry>,
    displays: Vec<Display>,
    active: Option<Card>,
    pending: Option<(Card, Instant)>,
    hide_at: Option<Instant>,
    tracking: bool,
    dpi: u32,
    on_open: Box<dyn Fn(Card)>,
    benchmark: bool,
}

impl Window {
    pub(super) fn new(benchmark: bool, on_open: impl Fn(Card) + 'static) -> Option<Self> {
        let instance = unsafe { GetModuleHandleW(null()) };
        static REGISTERED: OnceLock<bool> = OnceLock::new();
        if !*REGISTERED.get_or_init(|| {
            let class = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
                lpszClassName: CLASS,
                ..Default::default()
            };
            unsafe { RegisterClassW(&class) != 0 }
        }) {
            return None;
        }
        let state = Box::new(RefCell::new(State {
            layout: Layout::default(),
            data: None,
            geometry: None,
            displays: Vec::new(),
            active: None,
            pending: None,
            hide_at: None,
            tracking: false,
            dpi: 96,
            on_open: Box::new(on_open),
            benchmark,
        }));
        // The boxed state lives through DestroyWindow. The HWND has no owner so
        // hiding or minimizing the dashboard cannot hide this popup.
        // The isolated benchmark can expose the popup to screenshot tools
        // that omit tool windows. It uses the same nonactivating window path.
        let shell_style =
            if benchmark && std::env::var_os("TOKEN_MONITOR_BENCHMARK_DOCK_CAPTURE").is_some() {
                WS_EX_APPWINDOW
            } else {
                WS_EX_TOOLWINDOW
            };
        let window = unsafe {
            CreateWindowExW(
                shell_style | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                CLASS,
                TITLE,
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                instance,
                std::ptr::from_ref(state.as_ref()).cast::<c_void>(),
            )
        };
        (!window.is_null()).then_some(Self { window, state })
    }

    pub(super) fn update(&mut self, layout: &Layout, data: Readouts) {
        let mut state = self.state.borrow_mut();
        let changed = state.layout != *layout;
        if changed {
            state.active = None;
            state.pending = None;
            state.hide_at = None;
            unsafe {
                KillTimer(self.window, REVEAL);
                KillTimer(self.window, HIDE);
            }
            state.layout = layout.clone();
        }
        if state.data.as_ref() != Some(&data) {
            if state.benchmark {
                emit_benchmark(BenchmarkEvent::DockReadouts {
                    rail: data.rail.clone(),
                    cards: data.cards.clone(),
                });
            }
            state.data = Some(data);
            state.invalidate(self.window);
        }
        if changed || state.geometry.is_none() {
            state.displays = displays();
            state.reflow(self.window);
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        if !self.window.is_null() {
            // Destruction is synchronous on the window's creating thread.
            unsafe {
                DestroyWindow(self.window);
            }
        }
    }
}

impl State {
    fn reflow(&mut self, window: HWND) {
        let Some(display) = select_display(&self.displays, self.layout.display.as_deref()) else {
            self.geometry = None;
            unsafe {
                ShowWindow(window, SW_HIDE);
            }
            return;
        };
        let dpi = unsafe { GetDpiForWindow(window) };
        self.dpi = if dpi > 0 { dpi } else { 96 };
        let geometry = Geometry::new(
            display.work,
            self.layout.edge,
            self.dpi,
            self.layout.auto_hide,
            self.active.is_some(),
        );
        if Some(geometry) == self.geometry {
            self.invalidate(window);
            return;
        }
        let Rect {
            x,
            y,
            width,
            height,
        } = geometry.window;
        // Never focus the popup while showing or repositioning it. The DPI
        // callback posts a reflow because SetWindowPos can send it synchronously.
        let before = if self.benchmark {
            unsafe { GetForegroundWindow() }
        } else {
            null_mut()
        };
        self.geometry = Some(geometry);
        let placed = unsafe {
            SetWindowPos(
                window,
                HWND_TOPMOST,
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        };
        if placed == 0 {
            self.geometry = None;
            unsafe {
                ShowWindow(window, SW_HIDE);
            }
            return;
        }
        if self.benchmark {
            let work = display.work;
            emit_benchmark(BenchmarkEvent::DockPlacement {
                bounds: [x, y, width, height],
                work_area: [work.x, work.y, work.width, work.height],
                displays: self.displays.len(),
                dpi: self.dpi,
                primary: display.primary,
                edge: self.layout.edge.label(),
                card: self.active.map(Card::label),
                focus_preserved: before == unsafe { GetForegroundWindow() },
            });
        }
        self.invalidate(window);
    }

    fn invalidate(&self, window: HWND) {
        unsafe {
            InvalidateRect(window, null(), 0);
        }
    }

    fn motion(&mut self, window: HWND) {
        if !self.tracking {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: window,
                dwHoverTime: 0,
            };
            self.tracking = unsafe { TrackMouseEvent(&mut track) } != 0;
        }
        unsafe {
            KillTimer(window, HIDE);
        }
        self.hide_at = None;
        let item = cursor().and_then(|at| self.geometry?.rail_item(at.x, at.y));
        if let Some(item) = item {
            if self.active.is_some() && self.active != Some(item) {
                self.active = Some(item);
                if self.benchmark {
                    emit_benchmark(BenchmarkEvent::DockCard { card: item.label() });
                }
                self.invalidate(window);
            } else if self.active.is_none()
                && self.pending.is_none_or(|(pending, _)| pending != item)
            {
                self.pending = Some((item, Instant::now()));
                unsafe {
                    SetTimer(window, REVEAL, REVEAL_MS, None);
                }
            }
        }
    }

    fn leave(&mut self, window: HWND) {
        self.tracking = false;
        self.pending = None;
        unsafe {
            KillTimer(window, REVEAL);
        }
        if self.active.is_some() {
            self.hide_at = Some(Instant::now());
            unsafe {
                SetTimer(window, HIDE, HIDE_MS, None);
            }
        }
    }

    fn timer(&mut self, window: HWND, timer: WPARAM) {
        unsafe {
            KillTimer(window, timer);
        }
        let Some(geometry) = self.geometry else {
            return;
        };
        match timer {
            REVEAL => {
                let Some((pending, start)) = self.pending.take() else {
                    return;
                };
                self.active = cursor()
                    .and_then(|at| geometry.rail_item(at.x, at.y))
                    .filter(|&item| item == pending);
                if self.active.is_some() {
                    self.reflow(window);
                    self.record_transition("reveal", start);
                }
            }
            HIDE if cursor().is_none_or(|at| !geometry.window.contains(at.x, at.y)) => {
                self.active = None;
                self.reflow(window);
                if let Some(start) = self.hide_at.take() {
                    self.record_transition("hide", start);
                }
            }
            _ => (),
        }
    }

    fn record_transition(&self, kind: &'static str, start: Instant) {
        if self.benchmark {
            emit_benchmark(BenchmarkEvent::DockTransition {
                kind,
                elapsed_ms: start.elapsed().as_millis(),
            });
        }
    }
}

fn cursor() -> Option<POINT> {
    let mut point = POINT::default();
    (unsafe { GetCursorPos(&mut point) } != 0).then_some(point)
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        let create = unsafe { &*(lparam as *const CREATESTRUCTW) };
        unsafe {
            SetWindowLongPtrW(window, GWLP_USERDATA, create.lpCreateParams as isize);
        }
        return 1;
    }
    if message == WM_NCDESTROY {
        unsafe {
            SetWindowLongPtrW(window, GWLP_USERDATA, 0);
        }
        return unsafe { DefWindowProcW(window, message, wparam, lparam) };
    }
    match message {
        WM_CLOSE => return 0,
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SETTINGCHANGE => {
            unsafe {
                PostMessageW(window, LAYOUT_CHANGED, 0, 0);
            }
            return 0;
        }
        WM_ERASEBKGND => return 1,
        _ => (),
    }
    let state =
        unsafe { (GetWindowLongPtrW(window, GWLP_USERDATA) as *const RefCell<State>).as_ref() };
    if let Some(state) = state
        && let Ok(mut state) = state.try_borrow_mut()
    {
        match message {
            LAYOUT_CHANGED => {
                state.displays = displays();
                state.reflow(window);
            }
            WM_MOUSEMOVE => state.motion(window),
            WM_MOUSELEAVE => state.leave(window),
            WM_TIMER if matches!(wparam, REVEAL | HIDE) => state.timer(window, wparam),
            WM_LBUTTONUP => {
                let item = state.active.or_else(|| {
                    let at = cursor()?;
                    state.geometry?.rail_item(at.x, at.y)
                });
                if let Some(item) = item {
                    (state.on_open)(item);
                }
            }
            WM_PAINT => paint(window, &state),
            _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
        }
        0
    } else {
        unsafe { DefWindowProcW(window, message, wparam, lparam) }
    }
}

fn colorref(color: Color32) -> COLORREF {
    u32::from_le_bytes([color.r(), color.g(), color.b(), 0])
}

fn rect(bounds: Rect) -> RECT {
    RECT {
        left: bounds.x,
        top: bounds.y,
        right: bounds.x + bounds.width,
        bottom: bounds.y + bounds.height,
    }
}

fn fill(dc: HDC, bounds: RECT, color: Color32) {
    unsafe {
        SetDCBrushColor(dc, colorref(color));
        FillRect(dc, &bounds, GetStockObject(DC_BRUSH));
    }
}

struct Font(HFONT);

impl Font {
    fn new(height: i32, weight: i32) -> Self {
        Self(unsafe {
            CreateFontW(
                -height,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET.into(),
                0,
                0,
                CLEARTYPE_QUALITY.into(),
                0,
                w!("Segoe UI"),
            )
        })
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                DeleteObject(self.0);
            }
        }
    }
}

fn text(dc: HDC, font: &Font, mut bounds: RECT, label: &str, color: Color32, center: bool) {
    let wide: Vec<_> = label.encode_utf16().collect();
    let align = if center { DT_CENTER } else { DT_LEFT };
    unsafe {
        let previous = (!font.0.is_null()).then(|| SelectObject(dc, font.0));
        SetTextColor(dc, colorref(color));
        DrawTextW(
            dc,
            wide.as_ptr(),
            wide.len() as i32,
            &mut bounds,
            align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        if let Some(previous) = previous {
            SelectObject(dc, previous);
        }
    }
}

fn paint(window: HWND, state: &State) {
    let mut paint = PAINTSTRUCT::default();
    let dc = unsafe { BeginPaint(window, &mut paint) };
    if !dc.is_null()
        && let (Some(geometry), Some(data)) = (state.geometry, &state.data)
    {
        paint_content(dc, geometry, state, data);
    }
    unsafe {
        EndPaint(window, &paint);
    }
}

fn paint_content(dc: HDC, geometry: Geometry, state: &State, data: &Readouts) {
    let palette = Palette::for_dark(data.dark);
    let scale = |points| px(points, state.dpi);
    if state.layout.auto_hide && state.active.is_none() {
        fill(dc, rect(geometry.rail), palette.accent);
        return;
    }
    let font_size = |size: i32| (scale(size) as f32 * data.text_size.factor()).round() as i32;
    let label = Font::new(font_size(12), 400);
    let detail = Font::new(font_size(14), 400);
    let value = Font::new(font_size(16), 600);
    unsafe {
        SetBkMode(dc, TRANSPARENT as i32);
    }
    fill(dc, rect(geometry.rail), palette.card);
    let rail = geometry.rail;
    for (index, card) in Card::ALL.into_iter().enumerate() {
        let top = rail.height * index as i32 / 3;
        let bottom = rail.height * (index + 1) as i32 / 3;
        let mut row = RECT {
            left: rail.x + scale(3),
            top,
            right: rail.x + rail.width - scale(3),
            bottom,
        };
        if state.active == Some(card) {
            let marker_x = if state.layout.edge == super::Edge::Left {
                rail.x
            } else {
                rail.x + rail.width - scale(3)
            };
            fill(
                dc,
                RECT {
                    left: marker_x,
                    right: marker_x + scale(3),
                    ..row
                },
                palette.accent,
            );
        }
        row.bottom = top + (bottom - top) / 2;
        text(dc, &label, row, card.label(), palette.secondary, true);
        row.top = row.bottom;
        row.bottom = bottom - scale(5);
        text(dc, &value, row, &data.rail[index], palette.accent, true);
    }
    if let (Some(card), Some(active)) = (geometry.card, state.active) {
        let bounds = rect(card);
        fill(dc, bounds, palette.card);
        let join = if state.layout.edge == super::Edge::Left {
            bounds.left
        } else {
            bounds.right - 1
        };
        fill(
            dc,
            RECT {
                left: join,
                right: join + 1,
                ..bounds
            },
            palette.secondary,
        );
        let gutter = scale(15);
        let top = scale(12);
        let line = scale(26);
        let mut row = RECT {
            left: bounds.left + gutter,
            top,
            right: bounds.right - gutter,
            bottom: top + line,
        };
        let (title, index) = match active {
            Card::Usage => ("Today's usage", 0),
            Card::Sessions => ("Recent sessions", 1),
            Card::Limits => ("Codex quota (local)", 2),
        };
        text(dc, &value, row, title, palette.text, false);
        for text_label in &data.cards[index] {
            row.top += line;
            row.bottom += line;
            text(dc, &detail, row, text_label, palette.text, false);
        }
        row.top = bounds.bottom - scale(29);
        row.bottom = bounds.bottom - scale(5);
        let hint = if active == Card::Sessions {
            "Click to open Session history"
        } else {
            "Click to open Home"
        };
        text(dc, &label, row, hint, palette.secondary, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_display_follows_the_target_through_source_renumbering() {
        let primary = Display {
            name: "DISPLAY1".into(),
            ids: BTreeSet::from(["target-a".into()]),
            primary: true,
            work: Rect::default(),
        };
        assert_eq!(
            select_display(std::slice::from_ref(&primary), Some("target-b"))
                .unwrap()
                .preferred_id(),
            "target-a"
        );
        let moved = Display {
            name: "DISPLAY3".into(),
            ids: BTreeSet::from(["target-b".into(), "target-c".into()]),
            primary: false,
            work: Rect::default(),
        };
        let displays = [primary, moved];
        for target in ["target-b", "target-c"] {
            assert_eq!(
                select_display(&displays, Some(target)).unwrap().name,
                "DISPLAY3"
            );
        }
    }
}
