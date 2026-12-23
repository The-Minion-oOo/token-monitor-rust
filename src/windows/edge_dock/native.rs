use super::hover::{Change, Hover, Pointer, View};
use super::items::{Cell, Item, Meter};
use super::{Layout, Readouts, TriggerRange, Visibility, geometry::Geometry};
use crate::windows::{
    BenchmarkEvent,
    appearance::Palette,
    emit_benchmark,
    surface::{
        Display, Font, LAYOUT_CHANGED, Popup, Rect, cursor, displays, fill, fullscreen, invalidate,
        paint, popup_message, px, rect, select_display, text,
    },
};
use eframe::egui::Color32;
use std::ptr::null_mut;
use std::sync::OnceLock;
use std::time::Instant;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, DeleteObject, HDC, RGN_OR, SetBkMode, SetWindowRgn, TRANSPARENT,
};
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
    items: Vec<Item>,
    /// The item in the first row of a rail that is too long for the screen.
    first: usize,
    /// Wheel movement short of a full step.
    wheel: i32,
    data: Option<Readouts>,
    geometry: Option<Geometry>,
    displays: Vec<Display>,
    hover: Hover,
    pressed: Option<(View, Pointer)>,
    tracking: bool,
    dpi: u32,
    fullscreen: HWND,
    on_open: Box<dyn Fn(Item)>,
    benchmark: bool,
}

impl Window {
    pub(super) fn new(benchmark: bool, on_open: impl Fn(Item) + 'static) -> Option<Self> {
        static REGISTERED: OnceLock<bool> = OnceLock::new();
        let capture =
            benchmark && std::env::var_os("TOKEN_MONITOR_BENCHMARK_DOCK_CAPTURE").is_some();
        let state = State::new(benchmark, Box::new(on_open));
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
        if changed {
            state.hover = Hover::new(layout.visibility() == Visibility::AutoHide);
            state.pressed = None;
            state.layout = layout.clone();
            state.items = layout.items();
            state.first = 0;
        }
        let changed_data = state.data.as_ref() != Some(&data);
        if state.benchmark && changed_data {
            emit_benchmark(BenchmarkEvent::DockReadouts {
                rail: data.cells.iter().map(|cell| cell.value.clone()).collect(),
                cards: data
                    .cells
                    .iter()
                    .map(|cell| cell.rows.iter().map(|row| row.text.clone()).collect())
                    .collect(),
                order: data.cells.iter().map(|cell| cell.label).collect(),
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
    fn new(benchmark: bool, on_open: Box<dyn Fn(Item)>) -> Self {
        Self {
            layout: Layout::default(),
            items: Vec::new(),
            first: 0,
            wheel: 0,
            data: None,
            geometry: None,
            displays: Vec::new(),
            hover: Hover::new(true),
            pressed: None,
            tracking: false,
            dpi: 96,
            fullscreen: null_mut(),
            on_open,
            benchmark,
        }
    }

    fn reflow(&mut self, window: HWND, recheck_display: bool) {
        let Some(display) = select_display(&self.displays, self.layout.display.as_deref()) else {
            self.geometry = None;
            self.sync_visibility(window, recheck_display);
            return;
        };
        let dpi = unsafe { GetDpiForWindow(window) };
        self.dpi = if dpi > 0 { dpi } else { 96 };
        let card = self.hover.view.card();
        let lines = card.map(|card| self.cell(card).map_or(0, |cell| cell.rows.len()));
        let mut geometry = Geometry::new(
            display.work,
            self.layout.edge,
            self.layout.scales(self.dpi, display.work),
            self.hover.view == View::Peek,
            self.items.len(),
            lines,
        );
        self.first = self
            .first
            .min(self.items.len().saturating_sub(geometry.rows));
        if let (Some(card), Some(lines)) = (card, lines) {
            let row = card.saturating_sub(self.first).min(geometry.rows - 1);
            geometry = geometry.beside(row, lines);
        }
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
        clip(window, geometry);
        if self.benchmark {
            let work = display.work;
            emit_benchmark(BenchmarkEvent::DockPlacement {
                bounds: [x, y, width, height],
                work_area: [work.x, work.y, work.width, work.height],
                displays: self.displays.len(),
                dpi: self.dpi,
                primary: display.primary,
                edge: self.layout.edge.label(),
                card: self.card_label(),
                focus_preserved: before == unsafe { GetForegroundWindow() },
            });
        }
        invalidate(window);
        self.sync_visibility(window, recheck_display);
    }

    fn cell(&self, index: usize) -> Option<&Cell> {
        self.data.as_ref()?.cells.get(index)
    }

    fn card_label(&self) -> Option<&'static str> {
        Some(self.cell(self.hover.view.card()?)?.label)
    }

    /// Moves a long rail by one row for each full wheel step.
    fn scroll(&mut self, window: HWND, delta: i16) {
        let Some(geometry) = self.geometry.filter(|_| self.hover.view != View::Peek) else {
            self.wheel = 0;
            return;
        };
        let last = self.items.len().saturating_sub(geometry.rows);
        let rows = wheel_rows(&mut self.wheel, delta);
        let first = self.first.saturating_add_signed(rows).min(last);
        if first != self.first {
            self.first = first;
            self.pressed = None;
            self.reflow(window, false);
            self.update_hover(window);
        }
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
        if let Some(row) = geometry.rail_item(at.x, at.y)
            && self.first + row < self.items.len()
        {
            return Pointer::Cell(self.first + row);
        }
        if !geometry.window.contains(at.x, at.y) {
            return Pointer::Away;
        }
        let (x, y) = (at.x - geometry.window.x, at.y - geometry.window.y);
        if geometry.card.is_some_and(|card| card.contains(x, y)) {
            Pointer::Card
        } else if geometry.rail.contains(x, y) || geometry.full_card() {
            Pointer::Rail
        } else {
            Pointer::Away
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
                        && let Some(card) = self.card_label()
                    {
                        emit_benchmark(BenchmarkEvent::DockCard { card });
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
            if let Some(item) = self.items.get(card) {
                (self.on_open)(*item);
            }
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

/// A touchpad sends parts of a step. They add up until the direction changes.
fn wheel_rows(rest: &mut i32, delta: i16) -> isize {
    let delta = i32::from(delta);
    if rest.signum() == -delta.signum() {
        *rest = 0;
    }
    *rest += delta;
    let rows = *rest / WHEEL_DELTA as i32;
    *rest %= WHEEL_DELTA as i32;
    -rows as isize
}

/// Leaves only the rail and its card when the card is shorter than the rail.
fn clip(window: HWND, geometry: Geometry) {
    let region = |area: Rect| unsafe {
        CreateRectRgn(area.x, area.y, area.x + area.width, area.y + area.height)
    };
    unsafe {
        let whole = match geometry.card.filter(|_| !geometry.full_card()) {
            Some(card) => {
                let whole = region(geometry.rail);
                let card = region(card);
                CombineRgn(whole, whole, card, RGN_OR);
                DeleteObject(card);
                whole
            }
            None => null_mut(),
        };
        // Windows owns the region once it accepts it.
        if SetWindowRgn(window, whole, 0) == 0 && !whole.is_null() {
            DeleteObject(whole);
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
                WM_MOUSEWHEEL => state.scroll(window, (wparam >> 16) as i16),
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

fn quota_color(palette: Palette, left: Option<f64>) -> Option<Color32> {
    match left? {
        left if left <= 10.0 => Some(palette.error),
        left if left <= 25.0 => Some(palette.warning),
        _ => None,
    }
}

/// A quota bar in the provider's colour, or in a warning colour when it runs low.
fn paint_meter(dc: HDC, bounds: RECT, meter: Meter, color: Color32, palette: Palette, warn: bool) {
    let track = palette.secondary.gamma_multiply(0.3);
    fill(dc, bounds, palette.card.blend(track));
    let width = bounds.right - bounds.left;
    let filled = (f64::from(width) * meter.shown / 100.0).round() as i32;
    let filled = filled.max(i32::from(meter.shown > 0.0));
    let color = quota_color(palette, Some(meter.left))
        .filter(|_| warn)
        .unwrap_or(color);
    fill(
        dc,
        RECT {
            right: bounds.left + filled,
            ..bounds
        },
        color,
    );
}

fn paint_content(dc: HDC, geometry: Geometry, state: &State, data: &Readouts) {
    let palette = data.palette;
    let warn = state.layout.warn_colors;
    let scale = |points| px(points, geometry.scales.rail);
    if state.hover.view == View::Peek {
        fill(dc, rect(geometry.rail), palette.accent);
        return;
    }
    let font_size = |size: i32| (scale(size) as f32 * data.text_size.factor()).round() as i32;
    let label = Font::new(font_size(12), 400);
    let value = Font::new(font_size(16), 600);
    let detail = Font::new(font_size(11), 400);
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
    let shown = data.cells.iter().enumerate().skip(state.first);
    for (row_index, (index, cell)) in shown.take(geometry.rows).enumerate() {
        let std::ops::Range {
            start: top,
            end: bottom,
        } = geometry.rail_row(row_index);
        let mut row = RECT {
            left: rail.x + scale(3),
            top,
            right: rail.x + rail.width - scale(3),
            bottom,
        };
        if state.hover.view.card() == Some(index) {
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
        let height = bottom - top;
        let value_color = quota_color(palette, cell.left)
            .filter(|_| warn)
            .unwrap_or(palette.accent);
        // A plain cell splits its row in two. A second line needs thirds.
        let split = if cell.detail.is_some() || cell.meter.is_some() {
            [height / 3, height * 2 / 3]
        } else {
            [height / 2, height - scale(5)]
        };
        row.bottom = top + split[0];
        text(dc, &label, row, cell.label, palette.secondary, true);
        row.top = row.bottom;
        row.bottom = top + split[1];
        text(dc, &value, row, &cell.value, value_color, true);
        row.top = row.bottom;
        if let Some(text_label) = &cell.detail {
            row.bottom = bottom - scale(3);
            text(dc, &detail, row, text_label, palette.secondary, true);
        } else if let Some(meter) = cell.meter {
            row.left += scale(6);
            row.right -= scale(6);
            row.top += scale(4);
            row.bottom = row.top + scale(4);
            let color = cell.color.unwrap_or(palette.accent);
            paint_meter(dc, row, meter, color, palette, warn);
        }
    }
    if data.cells.is_empty() {
        let row = rect(rail);
        text(dc, &label, row, "Empty", palette.secondary, true);
    }
    // Dots mark the end of a rail that scrolls.
    let more = [
        (state.first > 0, rail.y + scale(1)),
        (
            state.first + geometry.rows < data.cells.len(),
            rail.y + rail.height - scale(3),
        ),
    ];
    for (_, top) in more.into_iter().filter(|(more, _)| *more) {
        for step in -1..=1 {
            let left = rail.x + rail.width / 2 + scale(5) * step - scale(1);
            let dot = RECT {
                left,
                top,
                right: left + scale(2),
                bottom: top + scale(2),
            };
            fill(dc, dot, palette.secondary);
        }
    }
    let active = state.hover.view.card().and_then(|card| state.cell(card));
    if let (Some(card), Some(cell)) = (geometry.card, active) {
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
        let title = row(geometry.card_row(0));
        text(dc, &value, title, &cell.title, palette.text, false);
        for (index, line) in cell.rows.iter().enumerate() {
            let mut bounds = row(geometry.card_row(index + 1));
            if let Some(meter) = line.meter {
                let track = RECT {
                    top: bounds.bottom - scale(4),
                    bottom: bounds.bottom - scale(1),
                    ..bounds
                };
                let color = cell.color.unwrap_or(palette.accent);
                paint_meter(dc, track, meter, color, palette, warn);
                bounds.bottom = track.top;
            }
            text(dc, &detail, bounds, &line.text, palette.text, false);
        }
        let hint = row(geometry.card_hint());
        text(dc, &label, hint, cell.hint, palette.secondary, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_touchpad_moves_one_row_for_each_full_step() {
        let mut rest = 0;
        let rows =
            [-30, -30, -30, -30, -100, 50, 70, -240].map(|delta| wheel_rows(&mut rest, delta));
        assert_eq!(rows, [0, 0, 0, 1, 0, 0, -1, 2]);
        assert_eq!(rest, 0);
    }

    #[test]
    fn low_quota_changes_colour_at_25_and_10_percent() {
        let palette = crate::windows::appearance::Palette::for_dark(true);
        let color = |left| quota_color(palette, left);
        assert_eq!(color(None), None);
        assert_eq!(color(Some(25.1)), None);
        assert_eq!(color(Some(25.0)), Some(palette.warning));
        assert_eq!(color(Some(10.0)), Some(palette.error));
    }

    /// Draws the rail with the card of `active` open.
    fn dock(name: &str, layout: Layout, dpi: u32, active: usize, first: usize) -> Vec<[u8; 3]> {
        use super::super::items::{cells, tests::style};
        use crate::windows::surface_facts::tests::with_facts;
        let work = Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1040,
        };
        let items = layout.items();
        let style = style(false, layout.items.is_none());
        let cells = with_facts(None, |facts| cells(&items, facts, &style)).cells;
        let geometry = Geometry::new(
            work,
            layout.edge,
            layout.scales(dpi, work),
            false,
            items.len(),
            Some(cells[active].rows.len()),
        )
        .beside(active.saturating_sub(first), cells[active].rows.len());
        let mut state = State::new(false, Box::new(|_| {}));
        state.layout = layout;
        state.items = items;
        state.first = first;
        state.hover.view = View::Card(active);
        state.data = Some(Readouts {
            cells,
            palette: style.palette,
            text_size: Default::default(),
        });
        let size = (geometry.window.width, geometry.window.height);
        let data = state.data.as_ref().unwrap();
        let picture = crate::windows::surface::tests::picture(name, size, |dc| {
            paint_content(dc, geometry, &state, data)
        });
        let colors: std::collections::BTreeSet<_> = picture.iter().collect();
        assert!(colors.len() > 20, "{name} has text and marks");
        picture
    }

    #[test]
    fn rails_and_cards_draw_off_screen_at_every_scale_without_leaking() {
        use super::super::items::tests::every_item;
        use crate::windows::surface::tests::handles;

        let custom = || Layout {
            items: Some(every_item()),
            ..Layout::default()
        };
        dock("dock-first-rows", Layout::default(), 96, 2, 0);
        for (dpi, percent) in [(96, 100), (144, 150), (192, 200), (288, 300)] {
            let name = format!("dock-custom-{percent}");
            dock(&name, custom(), dpi, 0, 0);
        }
        let top = dock("dock-top", custom(), 288, 1, 0);
        let scrolled = dock("dock-scrolled", custom(), 288, 1, 5);
        assert_ne!(top, scrolled);
        for index in 0..every_item().len() {
            dock(&format!("dock-card-{index}"), custom(), 96, index, 0);
        }
        let before = handles();
        for _ in 0..100 {
            dock("dock-repeat", custom(), 96, 0, 0);
        }
        let after = handles();
        // Each picture uses eight objects. Other tests hold a few of their own.
        assert!(after[0] < before[0] + 100, "{before:?} to {after:?}");
    }
}
