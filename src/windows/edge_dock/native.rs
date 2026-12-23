use super::hover::{Change, Hover, Pointer, View};
use super::{Card, Layout, Readouts, TriggerRange, Visibility, geometry::Geometry};
use crate::windows::{
    BenchmarkEvent,
    appearance::Palette,
    emit_benchmark,
    surface::{
        Display, Font, LAYOUT_CHANGED, Popup, Rect, cursor, displays, fill, fullscreen, invalidate,
        paint, popup_message, px, rect, select_display, text,
    },
};
use eframe::egui::{Color32, Visuals};
use std::ptr::null_mut;
use std::sync::OnceLock;
use std::time::Instant;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{HDC, SetBkMode, TRANSPARENT};
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_LBUTTON,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::w;

const CLASS: windows_sys::core::PCWSTR = w!("TokenMonitorRustEdgeDock");
const TITLE: windows_sys::core::PCWSTR = w!("Token Monitor Edge Dock");
const HOVER_TIMER: usize = 1;
const PEEK_POLL_MS: u32 = 90;
const OPEN_POLL_MS: u32 = 40;

pub(super) struct Window {
    watch: Option<fullscreen::Watch>,
    popup: Popup<State>,
}

struct State {
    layout: Layout,
    data: Option<Readouts>,
    geometry: Option<Geometry>,
    displays: Vec<Display>,
    hover: Hover,
    pressed: Option<(View, Pointer)>,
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
            hover: Hover::new(true),
            pressed: None,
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
        let watches = layout.hides_on_fullscreen() || layout.collapses_on_fullscreen();
        if watches && self.watch.is_none() {
            self.watch = Some(fullscreen::Watch::new(window));
        } else if !watches {
            self.watch = None;
        }
        let mut state = self.popup.state.borrow_mut();
        let changed = state.layout != *layout;
        let changed_order = state.layout.order != layout.order;
        if changed {
            state.hover = Hover::new(layout.visibility() == Visibility::AutoHide);
            state.pressed = None;
            state.layout = layout.clone();
        }
        let changed_data = state.data.as_ref() != Some(&data);
        if state.benchmark && (changed_data || changed_order) {
            emit_benchmark(BenchmarkEvent::DockReadouts {
                rail: data.rail.clone(),
                cards: data.cards.clone(),
                order: layout.order.map(Card::label),
            });
        }
        if changed_data {
            state.data = Some(data);
        }
        if changed || state.geometry.is_none() {
            state.displays = displays();
            state.reflow(window, true);
        } else if changed_data {
            state.reflow(window, false);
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
            self.layout.scales(self.dpi, display.work),
            self.hover.view == View::Peek,
            self.hover.view.card().map(|card| {
                self.data
                    .as_ref()
                    .map_or(0, |data| data.cards[card.index()].len())
            }),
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
                card: self.hover.view.card().map(Card::label),
                focus_preserved: before == unsafe { GetForegroundWindow() },
            });
        }
        invalidate(window);
        self.sync_visibility(window, recheck_display);
    }

    fn sync_visibility(&mut self, window: HWND, recheck_display: bool) {
        let previous = self.fullscreen;
        let collapses = self.layout.collapses_on_fullscreen();
        self.fullscreen = if collapses || self.layout.hides_on_fullscreen() {
            let display = select_display(&self.displays, self.layout.display.as_deref());
            fullscreen::tracked_window(window, display, previous, recheck_display)
        } else {
            null_mut()
        };
        if collapses && self.hover.set_auto_hide(!self.fullscreen.is_null()) {
            self.reflow(window, false);
            return;
        }
        let suppressed = self.suppressed();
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
            let previous_view = self.hover.view;
            self.hover.reset();
            self.pressed = None;
            if self.hover.view != previous_view {
                self.reflow(window, false);
            }
        }
        self.schedule_hover(window, Instant::now());
    }

    fn suppressed(&self) -> bool {
        !self.fullscreen.is_null() && self.layout.hides_on_fullscreen()
    }

    fn schedule_hover(&self, window: HWND, now: Instant) {
        unsafe {
            KillTimer(window, HOVER_TIMER);
            if self.geometry.is_none() || self.suppressed() {
                return;
            }
            let wait = self
                .hover
                .wait(now)
                .map(|wait| (wait.as_millis().max(1) as u32).min(OPEN_POLL_MS))
                .or(match self.hover.view {
                    View::Peek => Some(PEEK_POLL_MS),
                    View::Card(_) => Some(OPEN_POLL_MS),
                    View::Rail if self.hover.auto_hides() => Some(OPEN_POLL_MS),
                    View::Rail => None,
                });
            if let Some(wait) = wait {
                SetTimer(window, HOVER_TIMER, wait, None);
            }
        }
    }

    fn pointer(&self) -> Pointer {
        let Some(geometry) = self.geometry.filter(|_| !self.suppressed()) else {
            return Pointer::Away;
        };
        let Some(at) = cursor() else {
            return Pointer::Away;
        };
        if self.hover.view == View::Peek {
            if geometry.window.contains(at.x, at.y) {
                return Pointer::Handle;
            }
            let left_held = unsafe { GetAsyncKeyState(i32::from(VK_LBUTTON)) } < 0;
            let whole_rail = self.layout.trigger_range == TriggerRange::Rail;
            if (whole_rail && geometry.edge_wake.contains(at.x, at.y))
                || (!left_held && geometry.near_wake.contains(at.x, at.y))
            {
                return Pointer::WakeZone;
            }
            return Pointer::Away;
        }
        if let Some(card) = geometry.rail_item(at.x, at.y, self.layout.order) {
            return Pointer::Cell(card);
        }
        if !geometry.window.contains(at.x, at.y) {
            return Pointer::Away;
        }
        let (x, y) = (at.x - geometry.window.x, at.y - geometry.window.y);
        if geometry.card.is_some_and(|card| card.contains(x, y)) {
            Pointer::Card
        } else {
            Pointer::Rail
        }
    }

    fn update_hover(&mut self, window: HWND) {
        let now = Instant::now();
        if let Some(change) = self.hover.update(self.pointer(), now) {
            match change {
                Change::Reveal(start) => {
                    self.reflow(window, false);
                    self.record_transition("reveal", start);
                    self.hover.update(self.pointer(), now);
                }
                Change::FirstCard(start) => {
                    self.reflow(window, false);
                    self.record_transition("card", start);
                }
                Change::SwitchCard => {
                    if self.benchmark
                        && let Some(card) = self.hover.view.card()
                    {
                        emit_benchmark(BenchmarkEvent::DockCard { card: card.label() });
                    }
                    self.reflow(window, false);
                }
                Change::Hide(start) => {
                    self.reflow(window, false);
                    self.record_transition("hide", start);
                }
            }
        }
        self.schedule_hover(window, now);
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
        self.update_hover(window);
    }

    fn click(&mut self, window: HWND) {
        let before = self.hover.view;
        let pointer = self.pointer();
        if self.pressed.take() != Some((before, pointer)) {
            return;
        }
        if let Some(card) = self.hover.click(pointer) {
            (self.on_open)(card);
        } else if self.hover.view != before {
            self.reflow(window, false);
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
                    state.hover.reset();
                    state.pressed = None;
                    state.displays = displays();
                    state.reflow(window, true);
                }
                fullscreen::VISIBILITY_CHANGED => state.sync_visibility(window, false),
                WM_TIMER if wparam == fullscreen::PAUSE_CHECK_TIMER => {
                    state.sync_visibility(window, false)
                }
                WM_MOUSEMOVE => state.motion(window),
                WM_MOUSELEAVE => {
                    state.tracking = false;
                    state.pressed = None;
                    state.update_hover(window);
                }
                WM_TIMER if wparam == HOVER_TIMER => state.update_hover(window),
                WM_LBUTTONDOWN => state.pressed = Some((state.hover.view, state.pointer())),
                WM_LBUTTONUP => state.click(window),
                WM_CANCELMODE | WM_CAPTURECHANGED => state.pressed = None,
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

fn quota_color(data: &Readouts) -> Option<Color32> {
    let visuals = if data.dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    match data.quota_left? {
        left if left <= 10.0 => Some(visuals.error_fg_color),
        left if left <= 25.0 => Some(visuals.warn_fg_color),
        _ => None,
    }
}

fn paint_content(dc: HDC, geometry: Geometry, state: &State, data: &Readouts) {
    let palette = Palette::for_dark(data.dark);
    let scale = |points| px(points, geometry.scales.rail);
    if state.hover.view == View::Peek {
        fill(dc, rect(geometry.rail), palette.accent);
        return;
    }
    let font_size = |size: i32| (scale(size) as f32 * data.text_size.factor()).round() as i32;
    let label = Font::new(font_size(12), 400);
    let value = Font::new(font_size(16), 600);
    unsafe {
        SetBkMode(dc, TRANSPARENT as i32);
    }
    let rail = geometry.rail;
    fill(
        dc,
        rect(Rect {
            y: 0,
            height: geometry.window.height,
            ..rail
        }),
        palette.card,
    );
    for (index, card) in state.layout.order.into_iter().enumerate() {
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
        if state.hover.view.card() == Some(card) {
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
        text(
            dc,
            &value,
            row,
            &data.rail[card.index()],
            if card == Card::Limits && state.layout.warn_colors {
                quota_color(data).unwrap_or(palette.accent)
            } else {
                palette.accent
            },
            true,
        );
    }
    if let (Some(card), Some(active)) = (geometry.card, state.hover.view.card()) {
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
        let scale = |points| px(points, geometry.scales.card);
        let font_size = |size: i32| (scale(size) as f32 * data.text_size.factor()).round() as i32;
        let label = Font::new(font_size(12), 400);
        let detail = Font::new(font_size(14), 400);
        let value = Font::new(font_size(16), 600);
        let gutter = scale(15);
        let row = |span: std::ops::Range<i32>| RECT {
            left: bounds.left + gutter,
            top: span.start,
            right: bounds.right - gutter,
            bottom: span.end,
        };
        let title = match active {
            Card::Usage => "Today's usage",
            Card::Sessions => "Recent sessions",
            Card::Limits => "Codex quota (local)",
        };
        text(
            dc,
            &value,
            row(geometry.card_row(0)),
            title,
            palette.text,
            false,
        );
        for (index, text_label) in data.cards[active.index()].iter().enumerate() {
            let bounds = row(geometry.card_row(index + 1));
            text(dc, &detail, bounds, text_label, palette.text, false);
        }
        let hint = if active == Card::Sessions {
            "Click to open Session history"
        } else {
            "Click to open Home"
        };
        text(
            dc,
            &label,
            row(geometry.card_hint()),
            hint,
            palette.secondary,
            false,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn low_quota_changes_colour_at_25_and_10_percent() {
        let color = |quota_left| {
            quota_color(&Readouts {
                rail: Default::default(),
                cards: Default::default(),
                quota_left,
                dark: true,
                text_size: Default::default(),
            })
        };
        let visuals = Visuals::dark();
        assert_eq!(color(None), None);
        assert_eq!(color(Some(25.1)), None);
        assert_eq!(color(Some(25.0)), Some(visuals.warn_fg_color));
        assert_eq!(color(Some(10.0)), Some(visuals.error_fg_color));
    }
}
