use super::{Card, Layout, Readouts, geometry::Geometry};
use crate::windows::{
    BenchmarkEvent,
    appearance::Palette,
    emit_benchmark,
    surface::{
        Display, Font, LAYOUT_CHANGED, Popup, Rect, cursor, displays, fill, fullscreen, invalidate,
        paint, popup_message, px, rect, select_display, text,
    },
};
use std::ptr::null_mut;
use std::sync::OnceLock;
use std::time::Instant;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{HDC, SetBkMode, TRANSPARENT};
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::w;

const CLASS: windows_sys::core::PCWSTR = w!("TokenMonitorRustEdgeDock");
const TITLE: windows_sys::core::PCWSTR = w!("Token Monitor Edge Dock");
const REVEAL: usize = 1;
const HIDE: usize = 2;
const REVEAL_MS: u32 = 140;
const HIDE_MS: u32 = 320;

pub(super) struct Window {
    watch: Option<fullscreen::Watch>,
    popup: Popup<State>,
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
    fullscreen: HWND,
    on_open: Box<dyn Fn(Card)>,
    benchmark: bool,
}

impl Window {
    pub(super) fn new(benchmark: bool, on_open: impl Fn(Card) + 'static) -> Option<Self> {
        static REGISTERED: OnceLock<bool> = OnceLock::new();
        let capture =
            benchmark && std::env::var_os("TOKEN_MONITOR_BENCHMARK_DOCK_CAPTURE").is_some();
        let state = State {
            layout: Layout::default(),
            data: None,
            geometry: None,
            displays: Vec::new(),
            active: None,
            pending: None,
            hide_at: None,
            tracking: false,
            dpi: 96,
            fullscreen: null_mut(),
            on_open: Box::new(on_open),
            benchmark,
        };
        Popup::open(&REGISTERED, CLASS, TITLE, Some(window_proc), capture, state)
            .map(|popup| Self { watch: None, popup })
    }

    pub(super) fn update(&mut self, layout: &Layout, data: Readouts) {
        let window = self.popup.window;
        if layout.hide_on_fullscreen && self.watch.is_none() {
            self.watch = Some(fullscreen::Watch::new(window));
        } else if !layout.hide_on_fullscreen {
            self.watch = None;
        }
        let mut state = self.popup.state.borrow_mut();
        let changed = state.layout != *layout;
        if changed {
            state.cancel_hover(window);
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
            invalidate(window);
        }
        if changed || state.geometry.is_none() {
            state.displays = displays();
            state.reflow(window, true);
        }
    }
}

impl State {
    fn reflow(&mut self, window: HWND, recheck_display: bool) {
        let Some(display) = select_display(&self.displays, self.layout.display.as_deref()) else {
            self.geometry = None;
            self.sync_visibility(window, recheck_display);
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
            invalidate(window);
            self.sync_visibility(window, recheck_display);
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
        let placed =
            unsafe { SetWindowPos(window, HWND_TOPMOST, x, y, width, height, SWP_NOACTIVATE) };
        if placed == 0 {
            self.geometry = None;
            self.sync_visibility(window, recheck_display);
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
        invalidate(window);
        self.sync_visibility(window, recheck_display);
    }

    fn cancel_hover(&mut self, window: HWND) {
        self.active = None;
        self.pending = None;
        self.hide_at = None;
        unsafe {
            KillTimer(window, REVEAL);
            KillTimer(window, HIDE);
        }
    }

    fn sync_visibility(&mut self, window: HWND, recheck_display: bool) {
        let previous = self.fullscreen;
        self.fullscreen = if self.layout.hide_on_fullscreen {
            let display = select_display(&self.displays, self.layout.display.as_deref());
            fullscreen::tracked_window(window, display, previous, recheck_display)
        } else {
            null_mut()
        };
        let suppressed = !self.fullscreen.is_null();
        let visible = self.geometry.is_some() && !suppressed;
        let changed = fullscreen::show(window, visible);
        if self.benchmark
            && let Some(focus_preserved) = changed
        {
            emit_benchmark(BenchmarkEvent::DockVisibility {
                visible,
                fullscreen: suppressed,
                focus_preserved,
            });
        }
        if suppressed && previous.is_null() {
            let was_open = self.active.is_some();
            self.cancel_hover(window);
            if was_open {
                self.reflow(window, false);
            }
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
                invalidate(window);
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
                    self.reflow(window, false);
                    self.record_transition("reveal", start);
                }
            }
            HIDE if cursor().is_none_or(|at| !geometry.window.contains(at.x, at.y)) => {
                self.active = None;
                self.reflow(window, false);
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
                    state.displays = displays();
                    state.reflow(window, true);
                }
                fullscreen::VISIBILITY_CHANGED => state.sync_visibility(window, false),
                WM_TIMER if wparam == fullscreen::PAUSE_CHECK_TIMER => {
                    state.sync_visibility(window, false)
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
                WM_PAINT => paint(window, |dc| {
                    if let (Some(geometry), Some(data)) = (state.geometry, &state.data) {
                        paint_content(dc, geometry, state, data);
                    }
                }),
                _ => return false,
            }
            true
        })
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
        let std::ops::Range {
            start: top,
            end: bottom,
        } = geometry.rail_row(index);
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
