use super::cards::{InUse, Kind, Line, Meter};
use super::geometry::{Edge, Geometry, Grab, Place};
use super::glass::Glass;
use super::hover::{Change, Handle, Hover, Pointer, View};
use super::items::{Cell, Item};
use super::places::{Home, Spot, nearest};
use super::rail_motion::{self, Motion};
use super::shape::{self, Outline, Tint};
use super::stack::{self, Head, Side, Stack};
use super::{Event, Layout, QuotaHistory, Readouts, TriggerRange, Visibility};
use crate::desktop_locale::Language;
use crate::desktop_look::marks::Mark;
use crate::live_rate::RateUnit;
use crate::session_activity::State as Activity;
use crate::usage::Tool;
use crate::windows::codex_limits::account_switch::{Button, Cli};
use crate::windows::{
    BenchmarkEvent,
    appearance::Palette,
    composition::draw::{Picture, logo, named, refresh},
    emit_benchmark,
    limit_history::{Chart, DAYS},
    limit_readings::Provider,
    native::{HWND, NO_WINDOW},
    rate_chart,
    surface::{
        Canvas, Display, Font, HDC, Handler, Message, POINT, Popup, RECT, Rect, Unseen, WHEEL_STEP,
        button_held, capture_pointer, check_pointer, client_animations_enabled, clip, cursor,
        displays, fill, focus, follow_pointer, fullscreen, is_none, is_shown, kill_timer, px,
        raise, rect, release_pointer, seen, set_timer, text,
    },
    system_monitor::{Metric, dock::CardPlot},
};
use chrono::Utc;
use eframe::egui::{Color32, ColorImage, Pos2};
use std::collections::BTreeSet;
use std::time::Instant;

const CLASS: &str = "TokenMonitorRustEdgeDock";
const TITLE: &str = "Token Monitor Edge Dock";
const HOVER_TIMER: usize = 1;
const RETRY_TIMER: usize = 2;
const TURN_TIMER: usize = 3;
const MINUTE_TIMER: usize = 4;
const ROLL_TIMER: usize = 5;
/// The arc of a running tool turns in this many steps, so often.
const TURN_STEPS: u8 = 14;
const TURN_MS: u32 = 100;
/// The ring of a waiting session fades and comes back in this many of them.
const PULSE_STEPS: u8 = 24;
/// Both start over together after this many.
const TURNS: u8 = 168;
/// How often an open card writes its minutes again.
const MINUTE_MS: u32 = 30_000;
const PEEK_POLL_MS: u32 = 90;
const OPEN_POLL_MS: u32 = 40;
const MOTION_MS: u32 = 16;
/// The wait before a dock that could not be drawn is tried again.
const RETRY_MS: u32 = 2_000;
/// How long the glass stays away after it failed.
const GLASS_PAUSE: std::time::Duration = std::time::Duration::from_secs(10);
/// How far the pointer moves before a press becomes a drag.
const DRAG_START: i32 = 4;

pub(super) struct Window {
    watch: Option<fullscreen::Watch>,
    _seen: seen::Watch,
    popup: Popup<State>,
}

/// A press on the rail that is or can become a drag.
struct Drag {
    start: POINT,
    grab: Grab,
    /// Where the dock is now, once it moves: the display by its name, and the place there.
    at: Option<(String, Place)>,
}

struct State {
    /// The display this dock stays on, or `None` for the one that follows the settings.
    home: Home,
    layout: Layout,
    items: Vec<Item>,
    /// The item in the first row of a rail that is too long for the screen.
    first: usize,
    /// Wheel movement short of a full step.
    wheel: i32,
    data: Option<Readouts>,
    geometry: Option<Geometry>,
    glass: Option<Glass>,
    /// When the glass last failed, and how often. It gets three more tries.
    glass_lost: Option<(Instant, u8)>,
    /// Whether the last picture was to have glass behind it.
    blurs: bool,
    displays: Vec<Display>,
    hover: Hover,
    handle: Handle,
    /// The row of the open card that shows its history.
    history: Option<usize>,
    /// The usage cards show the models in place of the tools.
    models: bool,
    /// The lines of the open card above its first one on the screen.
    scrolled: i32,
    /// The groups of sessions that are open.
    groups: BTreeSet<String>,
    /// The row under the pointer that has a button for Codex, and whether that is under it too.
    over: Option<(usize, bool)>,
    pressed: Option<(View, Pointer)>,
    drag: Option<Drag>,
    tracking: bool,
    dpi: u32,
    /// How often the timer tried in vain to draw the dock.
    retries: u32,
    /// Whether the last try was in vain.
    undrawn: bool,
    unseen: Unseen,
    /// The step of the arcs, and whether they turn now.
    turn: u8,
    turning: bool,
    numbers: Motion,
    rolling: bool,
    /// Whether the open card follows the minutes.
    counting: bool,
    /// Whether the app knows that someone can see the rail.
    seen: bool,
    fullscreen: HWND,
    on_open: Box<dyn Fn(Item) + Send>,
    tell: Box<dyn Fn(Event) + Send>,
    benchmark: bool,
}

impl Window {
    pub(super) fn new(
        benchmark: bool,
        home: Home,
        on_open: impl Fn(Item) + Send + 'static,
        tell: impl Fn(Event) + Send + 'static,
    ) -> Option<Self> {
        let capture =
            benchmark && std::env::var_os("TOKEN_MONITOR_BENCHMARK_DOCK_CAPTURE").is_some();
        let state = State::new(benchmark, home, Box::new(on_open), Box::new(tell));
        let popup = Popup::surface(CLASS, TITLE, true, capture, state)?;
        Some(Self {
            watch: None,
            _seen: seen::Watch::new(popup.window),
            popup,
        })
    }

    pub(super) fn update(&mut self, layout: &Layout, data: Readouts, motion: rail_motion::Style) {
        let window = self.popup.window;
        let watches = layout.hides_on_fullscreen() || layout.collapses_on_fullscreen();
        if watches && self.watch.is_none() {
            self.watch = Some(fullscreen::Watch::new(window));
        } else if !watches {
            self.watch = None;
        }
        let state = &mut *self.popup.state.borrow_mut();
        let changed = state.layout != *layout;
        let motion_changed = state.numbers.use_style(motion);
        if changed {
            state.pressed = None;
            state.release(window);
            state.layout = layout.clone();
            state.displays = displays();
            state.hover = Hover::new(state.folds());
            state.handle = Handle::default();
            state.numbers.clear();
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
                    .map(|cell| {
                        let rows = cell.rows.iter().filter(|row| row.within.is_none());
                        rows.map(Line::whole).collect()
                    })
                    .collect(),
                order: data.cells.iter().map(|cell| cell.label).collect(),
            });
        }
        if changed_data {
            if state
                .data
                .as_ref()
                .is_none_or(|old| old.scope != data.scope)
            {
                crate::windows::surface::label_window(window, TITLE, data.scope);
            }
            if !changed
                && !motion_changed
                && state.seen
                && client_animations_enabled()
                && let (Some(before), Some(geometry)) = (&state.data, state.geometry)
            {
                let shown = |data: &Readouts| {
                    let first = state.first.min(data.cells.len());
                    first..(first + geometry.rows).min(data.cells.len())
                };
                state.numbers.record(
                    &before.cells[shown(before)],
                    &data.cells[shown(&data)],
                    Instant::now(),
                );
            }
            state.data = Some(data);
        }
        if changed || state.geometry.is_none() {
            if !changed {
                state.displays = displays();
            }
            state.reflow(window, true);
        } else if changed_data || motion_changed {
            state.reflow(window, false);
        }
    }
}

impl Window {
    /// Whether someone can see the rail now, and not only its handle.
    pub(super) fn is_seen(&self) -> bool {
        self.popup.state.borrow().seen
    }
}

impl State {
    fn new(
        benchmark: bool,
        home: Home,
        on_open: Box<dyn Fn(Item) + Send>,
        tell: Box<dyn Fn(Event) + Send>,
    ) -> Self {
        Self {
            home,
            layout: Layout::default(),
            items: Vec::new(),
            first: 0,
            wheel: 0,
            data: None,
            geometry: None,
            glass: None,
            glass_lost: None,
            blurs: false,
            displays: Vec::new(),
            hover: Hover::new(true),
            handle: Handle::default(),
            history: None,
            models: false,
            scrolled: 0,
            groups: BTreeSet::new(),
            over: None,
            pressed: None,
            drag: None,
            tracking: false,
            dpi: 96,
            retries: 0,
            undrawn: false,
            unseen: Default::default(),
            turn: 0,
            turning: false,
            numbers: Motion::default(),
            rolling: false,
            counting: false,
            seen: false,
            fullscreen: NO_WINDOW,
            on_open,
            tell,
            benchmark,
        }
    }

    /// The display and the place on it, while a drag holds the dock too.
    fn spot(&self) -> Option<Spot<'_>> {
        let drag = self.drag.as_ref().and_then(|drag| drag.at.as_ref());
        if let Some((name, place)) = drag
            && let Some(display) = self.displays.iter().find(|item| item.matches(name))
        {
            let place = *place;
            return Some(Spot { display, place });
        }
        self.layout.spot(&self.displays, self.home.as_deref())
    }

    /// Whether the dock hangs on no edge. Then it stays open.
    fn floats(&self) -> bool {
        self.spot().is_some_and(|spot| spot.place.across.is_some())
    }

    fn folds(&self) -> bool {
        self.layout.visibility() == Visibility::AutoHide && !self.floats()
    }

    fn reflow(&mut self, window: HWND, recheck_display: bool) {
        let Some(Spot { display, place }) = self.spot() else {
            self.geometry = None;
            self.sync_visibility(window, recheck_display);
            return;
        };
        // The window can still be on another display, so its own DPI doesn't count.
        let (work, bounds, primary) = (display.work, display.bounds, display.primary);
        self.dpi = display.dpi;
        let card = self.hover.view.card();
        let cell = card.and_then(|card| self.cell(card));
        let most = cell.map_or(0, |cell| {
            let opens = cell.rows.iter().position(|row| row.history.is_some());
            let tall =
                |rows: &[Line], open| self.stacked(cell, &rows.iter().collect::<Vec<_>>(), open);
            let tall =
                [tall(&cell.rows, opens), tall(&cell.models, None)].map(|stack| stack.tall());
            tall[0].max(tall[1]).min(stack::MOST)
        });
        let rows = self.card_rows();
        let opens = |row: &usize| rows.get(*row).is_some_and(|row| row.history.is_some());
        self.history = self.history.filter(opens);
        let total = self.stack().map_or(0, |stack| stack.tall());
        let mut geometry = Geometry::new(
            work,
            place,
            self.layout.scales(self.dpi, work, place.edge),
            self.hover.view == View::Peek,
            &self.layout.rings(),
            card.map(|_| most),
        );
        geometry = geometry
            .beside_bar(work, bounds)
            .grown(work, self.handle.value(Instant::now()));
        let first = self
            .first
            .min(self.items.len().saturating_sub(geometry.rows));
        if first != self.first {
            self.numbers.clear();
            self.first = first;
        }
        if let Some(card) = card {
            let row = card.saturating_sub(self.first).min(geometry.rows - 1);
            geometry = geometry.beside(row, total.min(stack::MOST));
        }
        self.scrolled = self.scrolled.min(total - geometry.card_room()).max(0);
        if Some(geometry) == self.geometry {
            self.drawn(window, geometry);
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
        let before = if self.benchmark { focus() } else { NO_WINDOW };
        self.geometry = Some(geometry);
        // The picture moves and sizes the window with its new content in one step.
        let placed = self.drawn(window, geometry) && raise(window);
        if !placed {
            self.geometry = None;
            self.sync_visibility(window, recheck_display);
            return;
        }
        if self.benchmark {
            emit_benchmark(BenchmarkEvent::DockPlacement {
                bounds: [x, y, width, height],
                work_area: [work.x, work.y, work.width, work.height],
                displays: self.displays.len(),
                dpi: self.dpi,
                primary,
                edge: place.edge.label(),
                card: self.card_label(),
                focus_preserved: before == focus(),
            });
        }
        self.sync_visibility(window, recheck_display);
    }

    /// Draws the dock, or sets a time to try again.
    fn drawn(&mut self, window: HWND, geometry: Geometry) -> bool {
        let drawn = self.draw(window, geometry);
        self.undrawn = !drawn;
        if drawn {
            self.retries = 0;
        } else {
            set_timer(window, RETRY_TIMER, self.retry_ms());
        }
        drawn
    }

    /// Twice as long after each retry, and about four minutes at most.
    fn retry_ms(&self) -> u32 {
        RETRY_MS << self.retries.min(7)
    }

    /// Shows the dock at its place. Everything outside its outline stays transparent.
    fn draw(&mut self, window: HWND, geometry: Geometry) -> bool {
        let blur = self.data.as_ref().is_some_and(|data| data.glass.blur);
        if blur != self.blurs {
            self.blurs = blur;
            // Windows 10 has none, and trying once is enough.
            self.glass = blur.then(Glass::open).flatten();
            self.glass_lost = None;
        } else if let Some((at, times)) = self.glass_lost
            && self.glass.is_none()
            && times <= 3
            && at.elapsed() > GLASS_PAUSE
        {
            self.glass = Glass::open();
            self.glass_lost = Some((Instant::now(), times + 1));
        }
        let Some(data) = &self.data else {
            return true;
        };
        let Some((canvas, outlines)) = self.picture(geometry, data) else {
            return false;
        };
        if !canvas.show(window, geometry.window) {
            return false;
        }
        // The handle is a plain line in the colour of the accent.
        let open = self.hover.view != View::Peek && is_shown(window);
        if let Some(glass) = &mut self.glass {
            if !open {
                glass.hide();
            } else if !glass.place(window, geometry.window, outlines) {
                // Without it the background has to carry the text.
                self.glass = None;
                let times = self.glass_lost.map_or(1, |(_, times)| times);
                self.glass_lost = Some((Instant::now(), times));
                return self.draw(window, geometry);
            }
        }
        true
    }

    /// How much of the background is left. Without the blur it has to carry the text.
    fn tint(&self, data: &Readouts) -> Tint {
        let least = if self.glass.is_some() { 0 } else { 230 };
        let alpha = if self.hover.view == View::Peek {
            255
        } else {
            data.glass.alpha.max(least)
        };
        Tint {
            base: data.palette.panel,
            alpha: f32::from(alpha) / 255.0,
        }
    }

    fn picture(&self, geometry: Geometry, data: &Readouts) -> Option<(Canvas, Vec<Outline>)> {
        let mut canvas = Canvas::new(geometry.window.width, geometry.window.height)?;
        paint_content(canvas.dc(), geometry, self, data);
        let row = self.hover.view.card();
        let row = row.map(|card| card.saturating_sub(self.first).min(geometry.rows - 1));
        let line = data.palette.outline();
        let (pixels, tint) = (canvas.pixels_mut(), self.tint(data));
        let outlines = shape::cut(pixels, geometry, geometry.edge, row, line, tint);
        Some((canvas, outlines))
    }

    fn cell(&self, index: usize) -> Option<&Cell> {
        self.data.as_ref()?.cells.get(index)
    }

    /// The rows of the open card.
    fn card_rows(&self) -> Vec<&Line> {
        let cell = self.hover.view.card().and_then(|card| self.cell(card));
        cell.map_or(Vec::new(), |cell| cell.shown(self.models, &self.groups))
    }

    /// Where these rows of a card stand.
    fn stacked(&self, cell: &Cell, rows: &[&Line], open: Option<usize>) -> Stack {
        let zoom = self
            .data
            .as_ref()
            .map_or(1.0, |data| data.text_size.factor());
        Stack::new(Head::of(cell), rows, open, zoom)
    }

    /// The same for what the open card shows now.
    fn stack(&self) -> Option<Stack> {
        let cell = self.cell(self.hover.view.card()?)?;
        Some(self.stacked(cell, &self.card_rows(), self.history))
    }

    fn card_label(&self) -> Option<&'static str> {
        Some(self.cell(self.hover.view.card()?)?.label)
    }

    /// Moves a long card for each full wheel step, or a long rail by one row.
    fn scroll(&mut self, window: HWND, delta: i16) {
        if self.pointer() == Pointer::Card {
            let rows = wheel_rows(&mut self.wheel, delta);
            self.scroll_card(window, 50 * rows as i32);
            return;
        }
        let Some(geometry) = self.geometry.filter(|_| self.hover.view != View::Peek) else {
            self.wheel = 0;
            return;
        };
        let last = self.items.len().saturating_sub(geometry.rows);
        let rows = wheel_rows(&mut self.wheel, delta);
        let first = self.first.saturating_add_signed(rows).min(last);
        if first != self.first {
            self.first = first;
            self.numbers.clear();
            self.pressed = None;
            self.reflow(window, false);
            self.update_hover(window);
        }
    }

    fn scroll_card(&mut self, window: HWND, points: i32) {
        let room = self.geometry.map_or(0, |geometry| geometry.card_room());
        let last = self.stack().map_or(0, |stack| stack.tall() - room);
        let scrolled = self.scrolled.saturating_add(points).min(last).max(0);
        if scrolled != self.scrolled {
            self.scrolled = scrolled;
            self.pressed = None;
            self.reflow(window, false);
        }
    }

    fn sync_visibility(&mut self, window: HWND, recheck_display: bool) {
        let previous = self.fullscreen;
        let collapses = self.layout.collapses_on_fullscreen() && !self.floats();
        self.fullscreen = if collapses || self.layout.hides_on_fullscreen() {
            let display = self.spot().map(|spot| spot.display);
            fullscreen::tracked_window(window, display, previous, recheck_display)
        } else {
            NO_WINDOW
        };
        if collapses && self.hover.set_auto_hide(!is_none(self.fullscreen)) {
            self.reflow(window, false);
            return;
        }
        let suppressed = self.suppressed();
        let visible = self.geometry.is_some() && !suppressed;
        let changed = fullscreen::show(window, visible);
        if let Some(glass) = self.glass.as_ref().filter(|_| !visible) {
            glass.hide();
        } else if changed.is_some()
            && let Some(geometry) = self.geometry
        {
            self.drawn(window, geometry);
        }
        self.sync_turning(window);
        if self.benchmark
            && let Some(focus_preserved) = changed
        {
            emit_benchmark(BenchmarkEvent::DockVisibility {
                visible,
                fullscreen: suppressed,
                focus_preserved,
            });
        }
        if suppressed && is_none(previous) {
            let previous_view = self.hover.view;
            self.hover.reset();
            self.handle = Handle::default();
            self.pressed = None;
            self.release(window);
            if self.hover.view != previous_view {
                self.reflow(window, false);
            }
        }
        self.schedule_hover(window, Instant::now());
    }

    /// The cells on the open rail.
    fn rail_cells(&self) -> impl Iterator<Item = &Cell> {
        let open = self.hover.view != View::Peek;
        let geometry = self.geometry.filter(|_| open);
        let rows = geometry.map_or(0, |geometry| geometry.rows);
        let cells = self.data.iter().flat_map(|data| &data.cells);
        cells.skip(self.first).take(rows)
    }

    /// Whether the rail shows the arc of a running tool.
    fn has_arc(&self) -> bool {
        self.rail_cells().any(|cell| cell.running && !cell.waiting)
    }

    /// Moves the rings and counts the minutes only while the dock can be drawn and seen, and
    /// tells the app when that changes.
    fn sync_turning(&mut self, window: HWND) {
        let shown = self.geometry.is_some() && !self.suppressed() && !self.undrawn;
        let shown = shown && !self.unseen.is_now();
        let seen = shown && self.hover.view != View::Peek;
        if seen != self.seen {
            self.seen = seen;
            (self.tell)(Event::Seen);
        }
        let timed = |row: &&Line| {
            row.moment.is_some() || row.cache_ends_ms.is_some() || row.resets.is_some()
        };
        let counting = shown && self.card_rows().iter().any(timed);
        if counting != self.counting {
            self.counting = counting;
            if counting {
                set_timer(window, MINUTE_TIMER, MINUTE_MS);
            } else {
                kill_timer(window, MINUTE_TIMER);
            }
        }
        let moves = self.has_arc() || self.rail_cells().any(|cell| cell.waiting);
        let turning = shown && moves && client_animations_enabled();
        if turning != self.turning {
            self.turning = turning;
            if turning {
                set_timer(window, TURN_TIMER, TURN_MS);
            } else {
                kill_timer(window, TURN_TIMER);
            }
        }
        let rolling = seen && self.numbers.active(Instant::now()) && client_animations_enabled();
        if !rolling {
            self.numbers.clear();
        }
        if rolling != self.rolling {
            self.rolling = rolling;
            if rolling {
                set_timer(window, ROLL_TIMER, MOTION_MS);
            } else {
                kill_timer(window, ROLL_TIMER);
            }
        }
    }

    fn suppressed(&self) -> bool {
        !is_none(self.fullscreen) && self.layout.hides_on_fullscreen()
    }

    fn schedule_hover(&self, window: HWND, now: Instant) {
        let wait = if self.geometry.is_none()
            || self.suppressed()
            || self.dragging()
            || self.unseen.is_now()
        {
            None
        } else if self.hover.view == View::Peek && self.handle.growing() {
            Some(MOTION_MS)
        } else {
            self.hover
                .wait(now)
                .map(|wait| (wait.as_millis().max(1) as u32).min(OPEN_POLL_MS))
                .or(match self.hover.view {
                    View::Peek => Some(PEEK_POLL_MS),
                    View::Card(_) => Some(OPEN_POLL_MS),
                    View::Rail if self.hover.auto_hides() => Some(OPEN_POLL_MS),
                    View::Rail => None,
                })
        };
        check_pointer(window, HOVER_TIMER, wait);
    }

    fn pointer(&self) -> Pointer {
        self.pointer_and_approach(true).0
    }

    fn pointer_and_approach(&self, painted_handle: bool) -> (Pointer, bool) {
        let Some(geometry) = self.geometry.filter(|_| !self.suppressed()) else {
            return (Pointer::Away, false);
        };
        let Some(at) = cursor() else {
            return (Pointer::Away, false);
        };
        if self.hover.view == View::Peek {
            let left_held = button_held();
            let whole_rail = self.layout.trigger_range == TriggerRange::Rail;
            let own_press = self.pressed == Some((View::Peek, Pointer::Handle));
            return peek_pointer(
                geometry,
                at,
                painted_handle,
                whole_rail,
                left_held,
                own_press,
            );
        }
        if let Some(row) = geometry.rail_item(at.x, at.y)
            && self.first + row < self.items.len()
        {
            return (Pointer::Cell(self.first + row), false);
        }
        if !geometry.window.contains(at.x, at.y) {
            return (Pointer::Away, false);
        }
        let (x, y) = (at.x - geometry.window.x, at.y - geometry.window.y);
        let pointer = if geometry.card.is_some_and(|card| card.contains(x, y)) {
            Pointer::Card
        } else if geometry.beside_card(x, y) || geometry.rail.contains(x, y) {
            Pointer::Rail
        } else {
            Pointer::Away
        };
        (pointer, false)
    }

    fn update_hover(&mut self, window: HWND) {
        if self.dragging() || self.unseen.is_now() {
            return;
        }
        let now = Instant::now();
        if self.layout.quota_history == QuotaHistory::Hover {
            self.open_history(window, self.history_row());
        }
        let over = self.switch_row();
        if self.over != over {
            self.over = over;
            self.reflow(window, false);
        }
        let (pointer, near) = self.pointer_and_approach(false);
        let grows = self.hover.view == View::Peek
            && self.handle.update(near, now, client_animations_enabled);
        if let Some(change) = self.hover.update(pointer, now) {
            self.history = None;
            self.scrolled = 0;
            match change {
                Change::Reveal(start) => {
                    self.handle = Handle::default();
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
        } else if grows
            && let (Some(geometry), Some(spot)) = (self.geometry, self.spot())
            && geometry
                .grown(spot.display.work, self.handle.value(now))
                .window
                != geometry.window
        {
            self.reflow(window, false);
        }
        self.schedule_hover(window, now);
    }

    /// The line of the card under the pointer. The head is line 0.
    fn line_at(&self, at: POINT) -> Option<usize> {
        let geometry = self.geometry?;
        let stack = self.stack()?;
        let (x, y) = (at.x - geometry.window.x, at.y - geometry.window.y);
        let [x, y] = geometry.card_point(x, y);
        if y < stack.head.height() * stack.zoom + 1.0 {
            return (y >= -(stack::TOP as f32)).then_some(0);
        }
        if y > (geometry.card_room() + stack::BOTTOM) as f32 {
            return None;
        }
        let right = x > self.card_width() / 2.0;
        let row = stack.row_at(y + self.scrolled as f32, right, self.history)?;
        Some(row + 1)
    }

    /// The width of the contents of the card, in points.
    fn card_width(&self) -> f32 {
        self.geometry
            .and_then(|geometry| Some((geometry.card?, geometry.scales.card)))
            .map_or(0.0, |(card, dpi)| {
                card.width as f32 * 96.0 / dpi.max(1) as f32 - 2.0 * stack::SIDE as f32
            })
    }

    /// The row under the pointer when it has a history.
    fn history_row(&self) -> Option<usize> {
        let at = cursor().filter(|_| self.pointer() == Pointer::Card)?;
        let row = self.line_at(at)?.checked_sub(1)?;
        self.card_rows().get(row)?.history.as_ref().map(|_| row)
    }

    /// The row under the pointer with a button for its account, and whether the button is under it.
    fn switch_row(&self) -> Option<(usize, bool)> {
        let at = cursor().filter(|_| self.pointer() == Pointer::Card)?;
        let row = self.line_at(at)?.checked_sub(1)?;
        Some((row, self.switch_button(row, at)?.1))
    }

    /// The account that the button of a row is for, and whether it is at this place.
    fn switch_button(&self, row: usize, at: POINT) -> Option<((Cli, u64), bool)> {
        let line = *self.card_rows().get(row)?;
        let Some(InUse::Switch(cli, slot, _)) = line.in_use else {
            return None;
        };
        let (geometry, data) = (self.geometry?, self.data.as_ref()?);
        let stack = self.stack()?;
        let top = stack.spots.get(row)?.top - self.scrolled as f32;
        let space = Space::new(geometry.card?, geometry.scales.card, stack.zoom);
        let button = space.button(line, top, data.language)?;
        let (x, y) = (at.x - geometry.window.x, at.y - geometry.window.y);
        let inside = (button.left..button.right).contains(&x);
        Some((
            (cli, slot),
            inside && (button.top..button.bottom).contains(&y),
        ))
    }

    /// Changes what the open card shows here. Returns whether there was a switch.
    fn switch(&mut self, window: HWND, at: POINT) -> bool {
        let (Some(index), Some(line)) = (self.hover.view.card(), self.line_at(at)) else {
            return false;
        };
        let (Some(cell), Some(card)) = (self.cell(index), self.geometry.and_then(|it| it.card))
        else {
            return false;
        };
        let Some(row) = line.checked_sub(1) else {
            let left = self.geometry.map_or(0, |it| it.window.x) + card.x;
            let switches = !cell.models.is_empty() && at.x >= left + card.width / 2;
            if switches {
                self.models = !self.models;
                self.history = None;
                self.scrolled = 0;
                self.reflow(window, false);
            }
            return switches;
        };
        if let Some(((cli, slot), true)) = self.switch_button(row, at) {
            (self.tell)(Event::Account(cli, slot));
            return true;
        }
        let rows = self.card_rows();
        let Some(&row) = rows.get(row) else {
            return false;
        };
        if let Some(group) = row.opens.clone() {
            if !self.groups.remove(&group) {
                self.groups.insert(group);
            }
            self.reflow(window, false);
            return true;
        }
        let rate = self.items.get(index).filter(|_| row.switches);
        if let Some(&Item::LiveRate { per_minute, .. }) = rate {
            let per_minute = !per_minute;
            (self.tell)(Event::Unit { per_minute });
        }
        rate.is_some()
    }

    fn open_history(&mut self, window: HWND, row: Option<usize>) {
        if self.history != row {
            self.history = row;
            // Its last line stays in sight.
            let history = self.stack().and_then(|stack| stack.history);
            if let Some([top, height]) = history {
                self.scrolled = self
                    .scrolled
                    .max((top + height).ceil() as i32 - stack::MOST);
            }
            self.reflow(window, false);
        }
    }

    fn dragging(&self) -> bool {
        self.drag.as_ref().is_some_and(|drag| drag.at.is_some())
    }

    /// Ends a press on the rail, and gives the pointer back unless another window has it by now.
    fn release(&mut self, window: HWND) {
        if self.drag.take().is_some() {
            release_pointer(window);
        }
    }

    fn press(&mut self, window: HWND) {
        let pointer = self.pointer();
        self.pressed = Some((self.hover.view, pointer));
        // Only the open rail moves. The handle opens it first.
        self.release(window);
        if matches!(pointer, Pointer::Rail | Pointer::Cell(_))
            && let Some(geometry) = self.geometry
            && let Some(start) = cursor()
        {
            let (x, y) = (start.x - geometry.window.x, start.y - geometry.window.y);
            self.drag = Some(Drag {
                start,
                grab: Grab::new(geometry, x, y),
                at: None,
            });
            capture_pointer(window);
        }
    }

    /// Moves the dock along with the pointer. Returns whether a drag is under way.
    fn follow(&mut self, window: HWND, at: POINT) -> bool {
        let Some(drag) = &self.drag else {
            return false;
        };
        let start = px(DRAG_START, self.dpi);
        let (x, y) = (at.x - drag.start.x, at.y - drag.start.y);
        if drag.at.is_none() && x * x + y * y < start * start {
            return false;
        }
        let display = match &self.home {
            Some(home) => self.displays.iter().find(|item| item.matches(home)),
            None => nearest(&self.displays, at.x, at.y),
        };
        let Some(display) = display else {
            return true;
        };
        let work = display.work;
        let rails = [Edge::Left, Edge::Top].map(|edge| {
            let scales = self.layout.scales(display.dpi, work, edge);
            Geometry::new(work, edge, scales, false, &self.layout.rings(), None)
        });
        let mut grab = drag.grab;
        let place = grab.carry(work, rails, (at.x, at.y));
        let next = Some((display.preferred_id().to_owned(), place));
        let moved = drag.at != next;
        let from = drag.at.as_ref().map(|(name, _)| name);
        let crossed = from.is_none_or(|name| !display.matches(name));
        if let Some(drag) = &mut self.drag {
            (drag.at, drag.grab) = (next, grab);
        }
        if moved {
            self.pressed = None;
            self.history = None;
            self.hover.hold();
            self.reflow(window, crossed);
        }
        true
    }

    /// Ends a press. Returns whether it was a drag, whose place is then saved.
    fn drop_dock(&mut self, window: HWND) -> bool {
        let dragged = self.dragging();
        let spot = self.spot().filter(|_| dragged);
        let moved = spot.map(|spot| self.layout.dropped(&self.displays, &self.home, spot));
        self.release(window);
        if let Some(moved) = moved {
            // The settings follow with the same place, so the rail stays open meanwhile.
            self.layout.apply(&moved);
            let folds = self.folds();
            self.hover.set_auto_hide(folds);
            (self.tell)(Event::Moved(moved));
            self.update_hover(window);
        }
        dragged
    }

    /// Puts the dock back when Windows ends a drag.
    fn cancel_drag(&mut self, window: HWND) {
        self.pressed = None;
        let dragged = self.dragging();
        self.release(window);
        if dragged {
            self.reflow(window, true);
        }
    }

    fn motion(&mut self, window: HWND, held: bool) {
        if !held {
            self.drop_dock(window);
        } else if let Some(at) = cursor()
            && self.follow(window, at)
        {
            return;
        }
        if !self.tracking {
            self.tracking = follow_pointer(window);
        }
        self.update_hover(window);
    }

    fn click(&mut self, window: HWND) {
        if self.drop_dock(window) {
            return;
        }
        let before = self.hover.view;
        let pointer = self.pointer();
        if self.pressed.take() != Some((before, pointer)) {
            return;
        }
        let row = self
            .history_row()
            .filter(|_| self.layout.quota_history == QuotaHistory::Click);
        if let Some(row) = row {
            let shut = self.history != Some(row);
            self.open_history(window, shut.then_some(row));
        } else if pointer == Pointer::Card && cursor().is_some_and(|at| self.switch(window, at)) {
        } else if let Some(card) = self.hover.click(pointer) {
            if let Some(item) = self.items.get(card) {
                (self.on_open)(*item);
            }
        } else if self.hover.view != before {
            self.handle = Handle::default();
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

fn peek_pointer(
    geometry: Geometry,
    at: POINT,
    painted_handle: bool,
    whole_rail: bool,
    left_held: bool,
    own_press: bool,
) -> (Pointer, bool) {
    let keeps_handle = own_press && geometry.window.contains(at.x, at.y);
    let near = (!left_held || keeps_handle) && geometry.approach.contains(at.x, at.y);
    let handle = if painted_handle {
        geometry.window
    } else {
        geometry.resting_handle
    };
    let pointer = if handle.contains(at.x, at.y) {
        Pointer::Handle
    } else if (whole_rail && geometry.edge_wake.contains(at.x, at.y))
        || (!left_held && geometry.near_wake.contains(at.x, at.y))
    {
        Pointer::WakeZone
    } else {
        Pointer::Away
    };
    (pointer, near)
}

/// A touchpad sends parts of a step. They add up until the direction changes.
fn wheel_rows(rest: &mut i32, delta: i16) -> isize {
    let delta = i32::from(delta);
    if rest.signum() == -delta.signum() {
        *rest = 0;
    }
    *rest += delta;
    let rows = *rest / WHEEL_STEP;
    *rest %= WHEEL_STEP;
    -rows as isize
}

impl Handler for State {
    fn handle(&mut self, window: HWND, message: Message) -> bool {
        match message {
            Message::LayoutChanged => {
                // A drag to a display with another scale also ends up here, and so does
                // every change of a Windows setting.
                let places = |displays: &[Display]| {
                    let place = |display: &Display| (display.bounds, display.work, display.dpi);
                    displays.iter().map(place).collect::<Vec<_>>()
                };
                let moved = places(&displays()) != places(&self.displays);
                if moved && !self.dragging() {
                    self.hover.reset();
                    self.handle = Handle::default();
                    self.pressed = None;
                }
                self.numbers.clear();
                self.displays = displays();
                self.reflow(window, true);
                if self.home.is_some() {
                    (self.tell)(Event::Displays);
                }
            }
            Message::VisibilityChanged => self.sync_visibility(window, false),
            Message::Moved { held } => self.motion(window, held),
            Message::Left => {
                self.tracking = false;
                self.pressed = None;
                self.update_hover(window);
            }
            Message::Wheel(delta) => self.scroll(window, delta),
            Message::Timer(RETRY_TIMER) => {
                kill_timer(window, RETRY_TIMER);
                self.retries += 1;
                self.reflow(window, true);
            }
            Message::Timer(HOVER_TIMER) => self.update_hover(window),
            Message::Timer(TURN_TIMER) => {
                self.turn = (self.turn + 1) % TURNS;
                // A ring that only fades takes fewer pictures.
                let moved = self.turn.is_multiple_of(3) || self.has_arc();
                if let Some(geometry) = self.geometry.filter(|_| moved) {
                    self.drawn(window, geometry);
                }
                // A dock that can't be drawn waits for its next try.
                self.sync_turning(window);
            }
            Message::Timer(ROLL_TIMER) => {
                self.sync_turning(window);
                if let Some(geometry) = self.geometry.filter(|_| self.seen) {
                    self.drawn(window, geometry);
                }
            }
            Message::Timer(MINUTE_TIMER) => {
                if let Some(geometry) = self.geometry {
                    self.drawn(window, geometry);
                }
                self.sync_turning(window);
            }
            Message::Locked(_) | Message::Dark(_) => {
                match message {
                    Message::Locked(locked) => self.unseen.locked = locked,
                    Message::Dark(dark) => self.unseen.dark = dark,
                    _ => (),
                }
                // Another window can have come above it meanwhile.
                if self.geometry.is_some() && !self.unseen.is_now() {
                    raise(window);
                }
                self.schedule_hover(window, Instant::now());
                self.sync_turning(window);
            }
            Message::Pressed => self.press(window),
            Message::Released => self.click(window),
            Message::Cancelled | Message::PointerLost => self.cancel_drag(window),
            Message::Timer(_) | Message::Paint => return false,
        }
        true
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
/// A bar with round ends.
fn paint_meter(dc: HDC, bounds: RECT, meter: Meter, color: Color32, palette: Palette, warn: bool) {
    let color = quota_color(palette, meter.left)
        .filter(|_| warn)
        .or(meter.color)
        .unwrap_or(color);
    let (width, height) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
    let mut picture = Picture::new(width, height);
    let (width, height) = (width as f32, height as f32);
    picture.round([0.0, 0.0, width, height], height / 2.0, color, 0.16);
    if meter.shown > 0.0 {
        let filled = (width * meter.shown as f32 / 100.0).clamp(height.min(width), width);
        let strength = if meter.quiet { 0.68 } else { 0.95 };
        picture.round([0.0, 0.0, filled, height], height / 2.0, color, strength);
    }
    picture.paint(dc, bounds.left, bounds.top, palette.panel);
}

/// What a session does: an open ring at work, two bars while it waits, a check in a ring once
/// its turn ended, and a faint dot when it is quiet.
fn activity_sign(
    side: i32,
    state: Activity,
    finished: bool,
    turn: Option<u8>,
    palette: Palette,
) -> Picture {
    let mut picture = Picture::new(side, side);
    let scale = side as f32 / 10.0;
    let center = [side as f32 / 2.0; 2];
    match state {
        Activity::Running => {
            let from = f32::from(turn.unwrap_or(0) % TURN_STEPS) / f32::from(TURN_STEPS);
            let points: Vec<_> = (0..=18)
                .map(|part| {
                    let share = from + 0.12 + part as f32 / 18.0 * 0.76;
                    let (sin, cos) = (share * std::f32::consts::TAU).sin_cos();
                    [center[0] + 4.0 * scale * sin, center[1] - 4.0 * scale * cos]
                })
                .collect();
            picture.line(&points, 1.1 * scale, palette.text, 0.9);
        }
        Activity::Waiting => {
            for x in [3.4, 6.6] {
                let bar = [[x, 2.4], [x, 7.6]].map(|at| at.map(|at| at * scale));
                picture.line(&bar, 1.5 * scale, palette.warning, 1.0);
            }
        }
        Activity::Idle if finished => {
            picture.arc(
                center,
                4.0 * scale,
                1.0,
                1.1 * scale,
                (palette.secondary, 1.0),
            );
            let check = [[3.1, 5.2], [4.5, 6.5], [7.0, 3.7]].map(|at| at.map(|at| at * scale));
            picture.line(&check, 1.1 * scale, palette.secondary, 1.0);
        }
        Activity::Idle => {
            picture.line(&[center], 4.5 * scale, palette.secondary, 0.45);
        }
    }
    picture
}

/// Points to the subagents below it once they are shown.
fn arrow(side: i32, open: bool, palette: Palette) -> Picture {
    let mut picture = Picture::new(side, side);
    let scale = side as f32 / 13.0;
    let points = [[5.0, 3.5], [8.0, 6.5], [5.0, 9.5]];
    let points = points.map(|[x, y]| if open { [y, x] } else { [x, y] });
    let points = points.map(|point| point.map(|at| at * scale));
    picture.line(&points, 1.2 * scale, palette.secondary, 1.0);
    picture
}

/// The curve of the live rate over the whole area.
fn paint_curve(dc: HDC, area: RECT, curve: &[Pos2], color: Color32, palette: Palette) {
    let mut picture = Picture::new(area.right - area.left, area.bottom - area.top);
    let [across, down] = [picture.width as f32, picture.height as f32];
    let [width, height] = rate_chart::SIZE;
    let points: Vec<_> = curve
        .iter()
        .map(|at| [at.x / width * across, at.y / height * down])
        .collect();
    picture.line(&points, down / 40.0, color, 1.0);
    picture.paint(dc, area.left, area.top, palette.panel);
}

/// The mark inside a ring of what is left, as wide as the picture.
fn ring(
    side: i32,
    left: Option<f64>,
    waiting: bool,
    turn: Option<u8>,
    provider: Provider,
    palette: Palette,
) -> Picture {
    let mut picture = Picture::new(side, side);
    let scale = side as f32 / 42.0;
    let (center, color) = ([side as f32 / 2.0; 2], provider.color(palette));
    let mut arc = |share, strength| {
        picture.arc(center, 18.5 * scale, share, 4.0 * scale, (color, strength));
    };
    arc(1.0, 0.2);
    if let Some(left) = left.filter(|left| *left > 0.0) {
        arc(left as f32 / 100.0, 1.0);
    }
    if waiting {
        let share = f32::from(turn.unwrap_or(0) % PULSE_STEPS) / f32::from(PULSE_STEPS);
        let strength = 0.775 + 0.225 * (share * std::f32::consts::TAU).cos();
        let ink = (palette.warning, strength);
        picture.arc(center, 14.0 * scale, 1.0, 1.5 * scale, ink);
    } else if let Some(turn) = turn {
        let points = [0, 1, 2, 3, 4, 5, 6, 7, 8].map(|part| {
            let share = f32::from(turn % TURN_STEPS) / f32::from(TURN_STEPS) + part as f32 / 32.0;
            let (sin, cos) = (share * std::f32::consts::TAU).sin_cos();
            [
                center[0] + 14.0 * scale * sin,
                center[1] - 14.0 * scale * cos,
            ]
        });
        picture.line(&points, 1.5 * scale, palette.text, 1.0);
    }
    let size = (17.0 * scale).round() as i32;
    let mark = logo(Mark::Provider(provider.entry().id), size, palette);
    picture.put(&mark, (side - size) / 2, (side - size) / 2);
    picture
}

/// The mark of a part of the computer inside a ring of how busy it is, or the one of all devices.
fn system_mark(
    side: i32,
    (metric, share): (Option<Metric>, Option<f64>),
    palette: Palette,
) -> Picture {
    let mut picture = Picture::new(side, side);
    let scale = side as f32 / 42.0;
    let Some(metric) = metric else {
        let mark = named("system-fleet", side, palette.text, palette);
        picture.put(&mark, 0, 0);
        return picture;
    };
    let (center, ink) = ([side as f32 / 2.0; 2], metric.dock_ink());
    picture.arc(center, 18.5 * scale, 1.0, 4.0 * scale, (ink, 0.2));
    if let Some(share) = share.filter(|share| *share > 0.0) {
        let share = share as f32 / 100.0;
        picture.arc(center, 18.5 * scale, share, 4.0 * scale, (ink, 1.0));
    }
    let size = (17.0 * scale).round() as i32;
    let mark = named(metric.logo(), size, palette.text, palette);
    picture.put(&mark, (side - size) / 2, (side - size) / 2);
    picture
}

/// The line of a part of the computer, with the room under it and four quiet rules.
fn paint_plot(dc: HDC, area: RECT, plot: &CardPlot, unit: f32, palette: Palette) {
    // The rules are as fine as the picture is small.
    let mut picture = Picture::new(area.right - area.left, area.bottom - area.top);
    let [width, height] = [picture.width as f32, picture.height as f32];
    let edge = [width * 5.0 / 560.0, height * 5.0 / 150.0];
    let inside = [width - 2.0 * edge[0], height - 2.0 * edge[1]];
    let place = |[x, y]: [f32; 2]| [edge[0] + x * inside[0], edge[1] + y * inside[1]];
    for step in 0..=4 {
        let [_, y] = place([0.0, step as f32 / 4.0]);
        let mut left = 0.0;
        while left < width {
            let dash = [
                left,
                y - 0.25 * unit,
                (0.8 * edge[0]).min(width - left),
                0.5 * unit,
            ];
            picture.block(dash, palette.text, 0.13);
            left += 1.8 * edge[0];
        }
    }
    for (ink, filled, runs) in &plot.lines {
        for run in runs {
            let points: Vec<_> = run.iter().copied().map(place).collect();
            if *filled {
                for ends in points.windows(2) {
                    let [from, to] = [ends[0], ends[1]];
                    for x in from[0].round() as i32..to[0].round() as i32 {
                        let part = (x as f32 + 0.5 - from[0]) / (to[0] - from[0]).max(0.01);
                        let y = from[1] + (to[1] - from[1]) * part.clamp(0.0, 1.0);
                        picture.block([x as f32, y, 1.0, (height - y).max(0.0)], *ink, 0.09);
                    }
                }
            }
            picture.line(&points, 1.5 * unit, *ink, 1.0);
            // A dot marks the newest reading.
            if let Some(last) = run.last().filter(|last| last[0] > 0.999) {
                picture.line(&[place(*last)], 5.0 * unit, *ink, 1.0);
            }
        }
    }
    picture.paint(dc, area.left, area.top, palette.panel);
}

/// The icon of a program, made to fit.
fn program_icon(icon: &ColorImage, side: i32) -> Picture {
    let mut picture = Picture::new(side, side);
    let [wide, high] = icon.resolution();
    let span = |at: i32, whole: usize| {
        let from = at as usize * whole / side.max(1) as usize;
        let to = (at as usize + 1) * whole / side.max(1) as usize;
        from..to.max(from + 1).min(whole.max(1))
    };
    if wide == 0 || high == 0 {
        return picture;
    }
    for y in 0..side {
        for x in 0..side {
            let mut sum = [0_u32; 4];
            let mut count = 0;
            for row in span(y, high) {
                for pixel in &icon.pixels()[row * wide..][span(x, wide)] {
                    // The colours already have their transparency in them.
                    for (sum, part) in sum.iter_mut().zip(pixel.to_array()) {
                        *sum += u32::from(part);
                    }
                    count += 1;
                }
            }
            let [r, g, b, a] = sum.map(|part| (part / count.max(1)) as u8);
            let color = Color32::from_rgba_premultiplied(r, g, b, a);
            picture.pixels[(y * side + x) as usize] = color.to_srgba_unmultiplied();
        }
    }
    picture
}

/// One line, or two when the text is wider than the room for it.
fn lines_of<'a>(text: &'a str, font: &Font, room: i32) -> Vec<&'a str> {
    let wide = font.measure_width(text).is_some_and(|width| width > room);
    let spaces = text.match_indices(' ').map(|(at, _)| at);
    let middle = spaces.min_by_key(|at| at.abs_diff(text.len() / 2));
    match middle.filter(|_| wide) {
        Some(at) => vec![&text[..at], &text[at + 1..]],
        None => vec![text],
    }
}

/// What was left over time above what each day used.
fn paint_history(
    dc: HDC,
    area: RECT,
    chart: &Chart,
    color: Color32,
    palette: Palette,
    (language, font, dpi): (Language, &Font, u32),
) {
    let scale = |points: f32| points * dpi as f32 / 96.0;
    let (width, height) = (area.right - area.left, area.bottom - area.top);
    let line = scale(18.0) as i32;
    let caption = |top: i32, left: &str, right: &str| {
        let bounds = RECT {
            top,
            bottom: top + line,
            ..area
        };
        text(dc, font, bounds, left, palette.secondary, false);
        let taken = font.measure_width(right).unwrap_or(0);
        let left = area.right - taken;
        text(
            dc,
            font,
            RECT { left, ..bounds },
            right,
            palette.text,
            false,
        );
    };
    if chart.is_empty() {
        let note = language.phrase("History starts with successful readings.");
        let lines = lines_of(note, font, width);
        let top = (area.top + area.bottom - line * lines.len() as i32) / 2;
        for (index, note) in lines.into_iter().enumerate() {
            let top = top + line * index as i32;
            let bounds = RECT {
                top,
                bottom: top + line,
                ..area
            };
            text(dc, font, bounds, note, palette.secondary, false);
        }
        return;
    }
    let today = chart.today();
    let today = today
        .as_deref()
        .unwrap_or(language.phrase("Insufficient data"));
    caption(area.top, language.phrase("Remaining over time"), "");
    let used = format!("{} · {today}", language.phrase("Today"));
    caption(
        area.bottom - line,
        language.phrase("Daily quota usage"),
        &used,
    );
    let mut picture = Picture::new(width, height - 2 * line);
    let middle = picture.height as f32 / 2.0;
    let across = width as f32 - scale(2.0);
    let at = |[x, y]: [f32; 2]| {
        [
            scale(1.0) + x * across,
            scale(3.0) + (1.0 - y) * (middle - scale(7.0)),
        ]
    };
    let grid = palette.secondary;
    let base = |y: f32| [[0.0, y], [width as f32, y]];
    picture.line(&base(at([0.0, 0.0])[1] + scale(1.5)), 1.0, grid, 0.3);
    if chart.cycle && chart.money.is_none() {
        picture.line(&[at([0.0, 1.0]), at([1.0, 0.0])], scale(1.0), color, 0.3);
    }
    for points in &chart.lines {
        let points: Vec<_> = points.iter().copied().map(at).collect();
        picture.line(&points, scale(1.5), color, 1.0);
    }
    let floor = picture.height as f32 - 1.0;
    picture.line(&base(floor), 1.0, grid, 0.3);
    let step = width as f32 / DAYS as f32;
    for (index, bar) in chart.bars().into_iter().enumerate() {
        let Some(bar) = bar else { continue };
        let tall = (bar * (middle - scale(6.0))).max(scale(2.0));
        let wide = (step - scale(3.0)).min(scale(10.0));
        let left = step * (index as f32 + 0.5) - wide / 2.0;
        let bounds = [left, floor - tall, wide, tall];
        picture.block(bounds, color, 0.6);
    }
    picture.paint(dc, area.left, area.top + line, palette.panel);
}

/// The logos of the tools at work in the middle of a cell, then how many more there are.
fn paint_working(
    dc: HDC,
    (area, middle): (Rect, i32),
    tools: &[Tool],
    font: &Font,
    size: i32,
    gap: i32,
    palette: Palette,
) {
    const MOST: usize = 3;
    let shown = tools.len().min(MOST);
    let rest = tools.len() - shown;
    let rest = (rest > 0).then(|| format!("+{rest}"));
    let room = rest
        .as_ref()
        .map_or(0, |rest| gap + font.measure_width(rest).unwrap_or_default());
    let mut left = area.x + (area.width - (size + gap) * shown as i32 + gap - room) / 2;
    for &tool in &tools[..shown] {
        let logo = logo(Mark::Tool(tool), size, palette);
        logo.paint(dc, left, middle - size / 2, palette.panel);
        left += size + gap;
    }
    if let Some(rest) = rest {
        let bounds = RECT {
            left,
            top: middle - size,
            right: area.x + area.width,
            bottom: middle + size,
        };
        text(dc, font, bounds, &rest, palette.secondary, false);
    }
}

fn paint_content(dc: HDC, geometry: Geometry, state: &State, data: &Readouts) {
    let palette = data.palette;
    let warn = state.layout.warn_colors;
    let scale = |points| px(points, geometry.scales.rail);
    if state.hover.view == View::Peek {
        fill(dc, rect(geometry.rail), palette.accent);
        return;
    }
    let size = |size: f32| {
        let scale = geometry.scales.rail as f32 / 96.0;
        (size * scale * data.text_size.factor()).round() as i32
    };
    let compact = geometry.compact;
    let font = |points, weight| (size(points), Font::new(size(points), weight));
    // Windows spaces the bold letters of this size too far apart.
    let label = font(9.0, 400);
    let value = font(if compact { 11.0 } else { 12.0 }, 600);
    let detail = font(9.5, 400);
    let more = font(if compact { 8.0 } else { 8.5 }, 600).1;
    let rail = geometry.rail;
    let whole = Rect {
        x: 0,
        y: 0,
        ..geometry.window
    };
    fill(dc, rect(whole), palette.panel);
    // The height of each line and the text in it. Letters may reach past their line.
    let lines = |row, bounds: Rect, gap, lines: &[(i32, &Font, &str, Color32, Option<usize>)]| {
        let mut top = bounds.y;
        for &(height, font, content, color, field) in lines {
            // The value stands a little lower in its line, and the detail higher.
            let down = match field {
                Some(0) => scale(1),
                Some(_) => -scale(1),
                None => 0,
            };
            let line = RECT {
                left: bounds.x,
                top: top + down - height / 2,
                right: bounds.x + bounds.width,
                bottom: top + down + height + height / 2,
            };
            if let Some(field) = field {
                state.numbers.draw(
                    dc,
                    (row, field),
                    line,
                    font,
                    content,
                    [color, palette.panel],
                );
            } else {
                text(dc, font, line, content, color, true);
            }
            top += height + gap;
        }
    };
    let shown = data.cells.iter().enumerate().skip(state.first);
    for (row_index, (index, cell)) in shown.take(geometry.rows).enumerate() {
        let area = geometry.cell(row_index);
        let idle = cell.working.as_ref().is_some_and(Vec::is_empty);
        let known = !idle && !matches!(cell.value.as_str(), "—" | "--");
        let focused = state.hover.view.card() == Some(index);
        let ink = quota_color(palette, cell.tightest).filter(|_| warn && !cell.stale);
        let ink = ink.unwrap_or(match (known && !cell.stale, focused) {
            (false, _) => palette.secondary,
            (true, true) => palette.accent,
            (true, false) => palette.text,
        });
        let reading = (value.0, &value.1, cell.value.as_str(), ink, Some(0));
        let gap = scale(if compact { 2 } else { 3 });
        if cell.provider.is_some() || cell.system.is_some() {
            let side = scale(match (cell.system, compact) {
                (Some((None, _)), false) => 24,
                (Some((None, _)), true) => 22,
                (_, false) => 42,
                (_, true) => 34,
            });
            let gap = scale(if compact { 2 } else { 7 });
            let top = area.y + (area.height - side - gap - value.0) / 2 + scale(1);
            // A waiting ring keeps its full strength without animations.
            let moves = if cell.waiting {
                state.turning
            } else {
                cell.running
            };
            let turn = moves.then_some(state.turn);
            let picture = match (cell.provider, cell.system) {
                (Some(provider), _) => ring(side, cell.left, cell.waiting, turn, provider, palette),
                (None, system) => system_mark(side, system.unwrap_or_default(), palette),
            };
            picture.paint(dc, area.x + (area.width - side) / 2, top, palette.panel);
            let y = top + side + gap;
            lines(row_index, Rect { y, ..area }, 0, &[reading]);
        } else {
            if cell.button {
                let size = scale(if compact { 14 } else { 16 });
                let ink = if focused {
                    palette.accent
                } else {
                    palette.text
                };
                let arrow = refresh(size, ink, palette);
                let left = area.x + (area.width - size) / 2;
                let top = area.y + (area.height - size) / 2;
                arrow.paint(dc, left, top, palette.panel);
                continue;
            }
            let mut texts = vec![
                (label.0, &label.1, cell.caption, palette.secondary, None),
                reading,
            ];
            if let Some(content) = &cell.detail {
                texts.push((detail.0, &detail.1, content, palette.secondary, Some(1)));
            }
            let working = cell.working.as_deref().filter(|tools| !tools.is_empty());
            let below = working.map_or(0, |_| scale(if compact { 11 } else { 13 }) + gap);
            let height: i32 = texts.iter().map(|line| line.0 + gap).sum();
            let top =
                area.y + (area.height - height - below + gap) / 2 - working.map_or(0, |_| scale(1));
            lines(row_index, Rect { y: top, ..area }, gap, &texts);
            if let Some(tools) = working {
                let middle = top + height + (below - gap) / 2;
                let size = scale(if compact { 9 } else { 11 });
                paint_working(dc, (area, middle), tools, &more, size, scale(3), palette);
            }
        }
    }
    if data.cells.is_empty() {
        let row = rect(rail);
        let empty = data.language.phrase("Empty");
        text(dc, &label.1, row, empty, palette.secondary, true);
    }
    // Dots mark the end of a rail that scrolls.
    let more = [
        (state.first > 0, geometry.rail_row(0).start - scale(4)),
        (
            state.first + geometry.rows < data.cells.len(),
            geometry.rail_row(geometry.rows - 1).end + scale(2),
        ),
    ];
    let turned = geometry.edge.horizontal();
    for (_, along) in more.into_iter().filter(|(more, _)| *more) {
        for step in -1..=1 {
            let across = |start: i32, size: i32| start + size / 2 + scale(5) * step - scale(1);
            let (left, top) = if turned {
                (along, across(rail.y, rail.height))
            } else {
                (across(rail.x, rail.width), along)
            };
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
        paint_card(dc, geometry.scales.card, card, state, data, cell);
    }
}

/// Where the contents of a card stand in the window, for drawing them and for a click.
struct Space {
    card: Rect,
    unit: f32,
    zoom: f32,
}

impl Space {
    fn new(card: Rect, dpi: u32, zoom: f32) -> Self {
        let unit = dpi as f32 / 96.0;
        Self { card, unit, zoom }
    }

    fn px(&self, points: f32) -> i32 {
        (points * self.unit).round() as i32
    }

    /// The width of the contents in points.
    fn width(&self) -> f32 {
        self.card.width as f32 / self.unit - 2.0 * stack::SIDE as f32
    }

    fn place(&self, [left, right]: [f32; 2], top: f32, height: f32) -> RECT {
        let side = stack::SIDE as f32;
        let top = self.card.y + self.px(stack::TOP as f32 + top);
        RECT {
            left: self.card.x + self.px(side + left),
            top,
            right: self.card.x + self.px(side + right),
            bottom: top + self.px(height),
        }
    }

    fn font(&self, points: f32, weight: i32) -> Font {
        Font::mono((points * self.unit * self.zoom).round() as i32, weight)
    }

    /// Bold letters as far apart as plain ones, which Windows spaces wider at small sizes.
    fn bold(&self, points: f32) -> Font {
        let [plain, bold] = [400, 600].map(|weight| {
            let font = self.font(points, weight);
            font.measure_width("0000000000").unwrap_or(0)
        });
        let apart = (plain - bold) as f32 / 10.0;
        self.font(points, 600).spaced(apart.round() as i32)
    }

    /// The button behind the name of an account in the row at `top`. A long name makes room.
    fn button(&self, line: &Line, top: f32, language: Language) -> Option<RECT> {
        let Some(InUse::Switch(_, _, state)) = line.in_use else {
            return None;
        };
        let row = self.place([0.0, self.width()], top, 13.0 * self.zoom);
        let wide = |points, text: &str| self.font(points, 400).measure_width(text).unwrap_or(0);
        let width = wide(9.0, language.phrase(state.text())) + self.px(12.0);
        let end = row.right - wide(11.0, &line.value) - self.px(10.0);
        let left = row.left + wide(11.0, &line.text) + self.px(8.0);
        let left = left.min(end - width).max(row.left);
        let middle = (row.top + row.bottom) / 2;
        let half = self.px(10.0 * self.zoom);
        Some(RECT {
            left,
            top: middle - half,
            right: left + width,
            bottom: middle + half,
        })
    }
}

/// What an open card shows, in the text of the app like its pages.
fn paint_card(dc: HDC, dpi: u32, card: Rect, state: &State, data: &Readouts, cell: &Cell) {
    let Some(stack) = state.stack() else { return };
    let (palette, language, now) = (data.palette, data.language, Utc::now());
    let space = Space::new(card, dpi, stack.zoom);
    let (unit, zoom, width) = (space.unit, stack.zoom, space.width());
    let px = |points| space.px(points);
    let side = stack::SIDE as f32;
    let place = |across, top, height| space.place(across, top, height);
    let font = |points, weight| space.font(points, weight);
    let [tiny, small, plain, title] = [9.0, 10.0, 11.0, 12.0].map(|points| font(points, 400));
    let strong = font(10.0, 600);
    let shown = |points: f32, weight| Font::new((points * unit * zoom).round() as i32, weight);
    let figure = shown(30.0, 600).spaced(-px(1.0));
    let amount = shown(12.0, 600);
    let (ink, quiet) = (palette.text, palette.secondary);
    // Letters may reach past their line.
    let write = |font: &Font, bounds: RECT, content: &str, color| {
        let room = px(3.0);
        let bounds = RECT {
            top: bounds.top - room,
            bottom: bounds.bottom + room,
            ..bounds
        };
        text(dc, font, bounds, content, color, false);
    };
    // A text at the right end. Returns where it starts.
    let ending = |font: &Font, bounds: RECT, content: &str, color| {
        let taken = font.measure_width(content).unwrap_or(0);
        let left = (bounds.right - taken).max(bounds.left);
        write(font, RECT { left, ..bounds }, content, color);
        left
    };
    let round = |bounds: RECT, radius: f32, strength: f32| {
        let (width, height) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
        let mut picture = Picture::new(width, height);
        let whole = [0.0, 0.0, width as f32, height as f32];
        picture.round(whole, radius * unit, ink, strength);
        picture.paint(dc, bounds.left, bounds.top, palette.panel);
    };
    let mark = |mark, bounds: RECT, points: f32| {
        let size = px(points * zoom);
        let top = (bounds.top + bounds.bottom - size) / 2;
        logo(mark, size, palette).paint(dc, bounds.left, top, palette.panel);
    };
    let color = cell.provider.map(|provider| provider.color(palette));
    let color = color.unwrap_or(palette.accent);
    let warn = state.layout.warn_colors && !cell.stale;

    let mut head = place([0.0, width], 0.0, stack.head.height() * zoom);
    match stack.head {
        Head::Switch => {
            let names = ["Tools", "Models"].map(|name| language.phrase(name));
            let switch = font(9.5, 400);
            let wide = names.map(|name| switch.measure_width(name).unwrap_or(0) + px(14.0));
            head.left = head.right - wide[0] - wide[1] - px(5.0);
            round(head, 8.0, 0.07);
            let mut left = head.left + px(2.0);
            for (index, name) in names.into_iter().enumerate() {
                let option = RECT {
                    left,
                    top: head.top + px(2.0),
                    right: left + wide[index],
                    bottom: head.bottom - px(2.0),
                };
                let chosen = state.models == (index == 1);
                if chosen {
                    round(option, 6.0, 0.13);
                }
                text(
                    dc,
                    &switch,
                    option,
                    name,
                    if chosen { ink } else { quiet },
                    true,
                );
                left = option.right + px(1.0);
            }
            let bounds = RECT {
                left: card.x + px(side),
                right: head.left - px(6.0),
                ..head
            };
            write(&plain, bounds, &cell.title, quiet);
        }
        Head::Plain => {
            head.right = ending(&small, head, &cell.note, quiet) - px(8.0);
            if let Some(live) = cell.live {
                let side = px(5.0 * zoom);
                let mut dot = Picture::new(side, side);
                let (tone, strength) = match live {
                    true => (palette.success(), 1.0),
                    false => (quiet, 0.5),
                };
                dot.line(&[[side as f32 / 2.0; 2]], side as f32, tone, strength);
                let top = (head.top + head.bottom - side) / 2;
                dot.paint(dc, head.right - px(2.0), top, palette.panel);
                head.right -= px(8.0);
            }
            write(&plain, head, &cell.title, quiet);
        }
        Head::Provider => {
            head.right = ending(&small, head, &cell.note, quiet) - px(8.0);
            if let Some(provider) = cell.provider {
                mark(Mark::Provider(provider.entry().id), head, 12.0);
                head.left += px(20.0 * zoom);
            }
            write(&title, head, &cell.title, ink);
        }
        Head::System => {
            let metric = cell.system.and_then(|(metric, _)| metric);
            let (name, tone) = metric.map_or(("system-fleet", ink), |metric| {
                (metric.logo(), metric.dock_ink())
            });
            let size = px(18.0 * zoom);
            let top = (head.top + head.bottom - size) / 2;
            named(name, size, tone, palette).paint(dc, head.left, top, palette.panel);
            head.left += px(26.0 * zoom);
            write(&space.bold(12.0), head, &cell.title, ink);
            ending(&space.bold(12.0), head, &cell.note, tone);
        }
    }

    let room = card.height as f32 / unit - (stack::TOP + stack::BOTTOM) as f32;
    let scrolled = state.scrolled as f32;
    let clip = clip(dc);
    if stack.height > room + 1.0 {
        // Scrolled rows end at the head.
        let top = stack.head.height() * zoom + 4.0;
        let area = place(
            [-side, width + side],
            top,
            room - top + stack::BOTTOM as f32,
        );
        clip.to(area);
        let tall = room - top;
        let share = |points: f32| tall * points / (stack.height - top);
        let thumb = [width + side - 6.0, width + side - 4.0];
        let thumb = place(thumb, top + share(scrolled), share(tall));
        fill(dc, thumb, palette.panel.blend(quiet.gamma_multiply(0.5)));
    }
    for rule in &stack.rules {
        // Both ends fade out.
        let line = place([0.0, width], rule - scrolled, 1.0);
        let mut picture = Picture::new(line.right - line.left, 1);
        let wide = picture.width as f32;
        for x in 0..picture.width {
            let end = (x as f32 + 0.5).min(wide - x as f32 - 0.5) / (0.22 * wide);
            picture.block([x as f32, 0.0, 1.0, 1.0], ink, 0.09 * end.min(1.0));
        }
        picture.paint(dc, line.left, line.top, palette.panel);
    }
    let rows = state.card_rows();
    for (index, (line, spot)) in rows.iter().zip(&stack.spots).enumerate() {
        let top = spot.top - scrolled;
        if top + spot.height < 0.0 || top > room + stack::BOTTOM as f32 {
            continue;
        }
        // Boxes stand closer together than limits.
        let apart = match line.kind {
            Kind::Tile => 4.0,
            Kind::Reading => 8.0,
            _ => 6.0,
        };
        let mut across = match spot.side {
            Side::Whole => [0.0, width],
            Side::Left => [0.0, width / 2.0 - apart],
            Side::Right => [width / 2.0 + apart, width],
        };
        if line.within.is_some() {
            across[0] += 16.0;
        }
        let part = |down: f32, height: f32| place(across, top + down * zoom, height * zoom);
        let (name, end) = (line.label(language, now), line.end(language, now));
        let meter = |down: f32| {
            if let Some(meter) = line.meter {
                paint_meter(dc, part(down, 6.0), meter, color, palette, warn);
            }
        };
        let gap = px(8.0);
        match line.kind {
            Kind::Total => {
                write(&figure, part(0.0, 31.5), &name, ink);
                write(&plain, part(37.5, 13.2), &line.note, quiet);
            }
            Kind::Part => {
                let mut bounds = part(0.0, 13.2);
                ending(&small, bounds, &line.note, quiet);
                bounds.right -= px(39.0 * zoom);
                bounds.right = ending(&plain, bounds, &end, ink) - gap;
                if let Some(logo) = line.mark {
                    mark(logo, bounds, 13.0);
                }
                bounds.left += px(22.0 * zoom);
                write(&plain, bounds, &name, ink);
                meter(19.2);
            }
            Kind::Window => {
                let mut bounds = part(0.0, 12.0);
                bounds.right = ending(&small, bounds, &end, ink) - px(4.0);
                write(&small, bounds, &name, quiet);
                meter(17.0);
                if let Some((end, reset)) = line.resets {
                    let reset = crate::windows::limits_view::reset_text(language, end, reset, now);
                    write(&tiny, part(28.0, 11.0), &reset, quiet);
                }
            }
            Kind::Tile => {
                round(part(0.0, 54.0), 9.0, 0.05);
                let inside = |down, height| {
                    let bounds = part(down, height);
                    RECT {
                        left: bounds.left + px(9.0),
                        right: bounds.right - px(9.0),
                        ..bounds
                    }
                };
                write(&tiny, inside(7.0, 10.0), &name, quiet);
                write(&amount, inside(19.0, 16.0), &end, ink);
                write(&tiny, inside(37.0, 10.0), &line.note, quiet);
            }
            Kind::Figure => {
                let mut bounds = part(0.0, 31.5);
                bounds.right = ending(&small, bounds, &end, quiet) - gap;
                write(&figure, bounds, &name, ink);
                if let Some(meter) = line.meter {
                    paint_meter(dc, part(43.5, 5.0), meter, color, palette, false);
                }
            }
            Kind::Reading => {
                let mut bounds = part(0.0, 12.0);
                let side = px(5.0 * zoom);
                let mut dot = Picture::new(side, side);
                let (tone, strength) = match line.gauge {
                    Some((_, own)) => (own.unwrap_or(color), 1.0),
                    None => (ink, 0.22),
                };
                let middle = [side as f32 / 2.0; 2];
                dot.line(&[middle], side as f32, tone, strength);
                let top = (bounds.top + bounds.bottom - side) / 2;
                dot.paint(dc, bounds.left, top, palette.panel);
                bounds.left += px(11.0 * zoom);
                write(&small, bounds, &name, quiet);
                write(&title, part(16.0, 14.0), &end, ink);
            }
            Kind::Rate => {
                let live = cell.live == Some(true);
                let tone = if live { ink } else { quiet };
                let minutes = line.note == RateUnit::TokensPerMinute.label();
                // A rate per minute has more digits.
                let (size, below) = if minutes { (24.0, 11.0) } else { (30.0, 13.0) };
                let figure = shown(size, 600).spaced(-px(1.0));
                let curve = part(0.0, 52.0);
                let curve = RECT {
                    left: curve.right - (curve.right - curve.left) * 42 / 100,
                    ..curve
                };
                let bounds = RECT {
                    right: curve.left - px(12.0),
                    ..part(1.0, 31.5)
                };
                write(&figure, bounds, &name, tone);
                let left = bounds.left + figure.measure_width(&name).unwrap_or(0);
                let unit = RECT {
                    left: left + px(3.0),
                    top: bounds.top + px(11.0 * zoom),
                    ..bounds
                };
                write(&font(below, 600), unit, &line.note, quiet);
                let other = RECT {
                    right: curve.left - px(6.0),
                    ..part(38.0, 13.0)
                };
                write(&plain, other, &end, quiet);
                let tone = ink.lerp_to_gamma(palette.accent, 0.35);
                if line.curve.is_empty() {
                    let base = RECT {
                        top: curve.bottom - px(1.0),
                        ..curve
                    };
                    fill(dc, base, palette.panel.blend(ink.gamma_multiply(0.14)));
                } else {
                    paint_curve(dc, curve, &line.curve, tone, palette);
                }
            }
            Kind::Plot => {
                if let Some(plot) = &line.plot {
                    paint_plot(dc, part(0.0, 74.0), plot, unit * zoom, palette);
                    write(&tiny, part(-3.0, 11.0), &plot.most, quiet);
                    let below = part(80.0, 11.0);
                    ending(&tiny, below, &plot.end, quiet);
                    write(&tiny, below, &plot.start, quiet);
                }
            }
            Kind::Strip => {
                let whole = part(0.0, 34.0);
                let count = line.strip.len().max(1) as i32;
                let size = px(15.0 * zoom);
                for (index, (metric, value)) in (0..).zip(&line.strip) {
                    let wide = whole.right - whole.left;
                    let column = RECT {
                        left: whole.left + wide * index / count,
                        right: whole.left + wide * (index + 1) / count,
                        top: whole.top + size + px(3.0 * zoom),
                        bottom: whole.bottom,
                    };
                    let left = (column.left + column.right - size) / 2;
                    let mark = named(metric.logo(), size, metric.dock_ink(), palette);
                    mark.paint(dc, left, whole.top, palette.panel);
                    text(dc, &small, column, value, ink, true);
                }
            }
            Kind::Task => {
                let mut bounds = part(0.0, 15.0);
                let size = px(15.0 * zoom);
                let top = (bounds.top + bounds.bottom - size) / 2;
                if let Some(icon) = &line.icon {
                    let icon = program_icon(icon, size);
                    icon.paint(dc, bounds.left, top, palette.panel);
                } else if let Some(logo) = line.mark {
                    mark(logo, bounds, 15.0);
                } else {
                    let square = RECT {
                        top,
                        right: bounds.left + size,
                        bottom: top + size,
                        ..bounds
                    };
                    round(square, 4.0, 0.12);
                    text(dc, &font(9.0, 600), square, &line.note, ink, true);
                }
                bounds.left += size + px(5.0);
                ending(&small, bounds, &end, ink);
                bounds.right -= px(66.0 * zoom);
                if let Some(meter) = line.meter {
                    let middle = (bounds.top + bounds.bottom) / 2;
                    let track = RECT {
                        left: bounds.right - px(width * 0.2),
                        top: middle - px(2.0),
                        right: bounds.right,
                        bottom: middle + px(2.0),
                    };
                    paint_meter(dc, track, meter, color, palette, false);
                    bounds.right = track.left - px(6.0);
                }
                write(&small, bounds, &name, ink);
            }
            Kind::Amounts => {
                let whole = part(0.0, 27.0);
                // The small texts stand on the line of the large value.
                let low = RECT {
                    top: whole.top + px(4.0 * zoom),
                    bottom: whole.bottom + px(4.0 * zoom),
                    ..whole
                };
                let large = space.bold(21.0);
                let mut left = whole.left;
                let mut put = |font: &Font, bounds: RECT, text: &str, tone| {
                    write(font, RECT { left, ..bounds }, text, tone);
                    left += font.measure_width(text).unwrap_or(0) + px(3.0 * zoom);
                };
                for (index, (name, value, tone)) in line.pairs.iter().enumerate() {
                    if index > 0 {
                        put(&small, low, " ", quiet);
                    }
                    if !name.is_empty() {
                        put(&small, low, name, tone.unwrap_or(quiet));
                    }
                    if index == 0 {
                        put(&large, whole, value, ink);
                    } else {
                        put(&space.bold(11.0), low, value, ink);
                    }
                }
                if !line.note.is_empty() {
                    put(&small, low, &line.note, quiet);
                }
            }
            Kind::Stats => {
                let whole = part(0.0, 32.0);
                let wide = whole.right - whole.left;
                let count = line.pairs.len().max(1) as i32;
                for (index, (name, value, _)) in (0..).zip(&line.pairs) {
                    let mut column = RECT {
                        left: whole.left + wide * index / count,
                        right: whole.left + wide * (index + 1) / count,
                        top: whole.top,
                        bottom: whole.top + px(12.0 * zoom),
                    };
                    if index > 0 {
                        let rule = RECT {
                            right: column.left + 1,
                            bottom: whole.bottom,
                            ..column
                        };
                        fill(dc, rule, palette.panel.blend(ink.gamma_multiply(0.09)));
                        column.left += px(11.0);
                    }
                    write(&small, column, name, quiet);
                    let below = RECT {
                        top: whole.top + px(18.0 * zoom),
                        bottom: whole.bottom,
                        ..column
                    };
                    write(&space.bold(12.0), below, value, ink);
                }
            }
            Kind::Device => {
                let mut bounds = part(0.0, 20.0);
                bounds.right = ending(&small, bounds, &end, palette.success()) - gap;
                write(&space.bold(15.0), bounds, &name, ink);
            }
            Kind::Bar => {
                if let Some(meter) = line.meter {
                    paint_meter(dc, part(0.0, 5.0), meter, color, palette, false);
                }
            }
            Kind::Quiet => write(&title, part(0.0, 15.0), &name, quiet),
            Kind::Section | Kind::Caption => {
                let mut bounds = part(0.0, 12.0);
                bounds.right = ending(&small, bounds, &end, quiet) - gap;
                if let Some(logo) = line.mark {
                    mark(logo, bounds, 13.0);
                    bounds.left += px(20.0 * zoom);
                }
                let font = match line.kind {
                    Kind::Section => &strong,
                    _ => &small,
                };
                write(font, bounds, &name, quiet);
            }
            Kind::Plain => {
                let mut bounds = part(0.0, 13.0);
                let tone = if line.state.is_some() || line.mark.is_none() {
                    ink
                } else {
                    quiet
                };
                bounds.right = ending(&plain, bounds, &end, tone) - px(10.0);
                if let Some(logo) = line.mark {
                    mark(logo, bounds, 10.0);
                    bounds.left += px(16.0 * zoom);
                }
                if let Some((activity, finished)) = line.state {
                    let turn = state.turning.then_some(state.turn);
                    let sign = activity_sign(px(10.0 * zoom), activity, finished, turn, palette);
                    let middle = (bounds.top + bounds.bottom - sign.height) / 2;
                    sign.paint(dc, bounds.left, middle, palette.panel);
                    bounds.left += px(16.0 * zoom);
                }
                match line.in_use {
                    Some(InUse::Current) => {
                        let size = px(8.0 * zoom);
                        let mut check = Picture::new(size, size);
                        let points = [[0.16, 0.54], [0.4, 0.78], [0.86, 0.24]];
                        let points = points.map(|point: [f32; 2]| point.map(|at| at * size as f32));
                        check.line(&points, 1.2 * unit * zoom, palette.accent, 1.0);
                        bounds.right -= size + px(5.0);
                        let taken = plain.measure_width(&name).unwrap_or(0);
                        let left = (bounds.left + taken).min(bounds.right) + px(5.0);
                        let top = (bounds.top + bounds.bottom - size) / 2;
                        check.paint(dc, left, top, palette.panel);
                    }
                    // Like on the Limits page it waits for the pointer, unless it says something.
                    Some(InUse::Switch(_, _, button)) => {
                        let lit = state.over.filter(|over| over.0 == index).map(|over| over.1);
                        if let Some(area) = space.button(line, top, language)
                            && (lit.is_some() || button != Button::Switch)
                        {
                            bounds.right = bounds.right.min(area.left - px(4.0));
                            let tone = match button {
                                Button::Failed(_) => palette.error,
                                _ if lit == Some(true) => palette.accent,
                                _ => ink,
                            };
                            let size = [area.right - area.left, area.bottom - area.top];
                            let mut picture = Picture::new(size[0], size[1]);
                            let [wide, high] = size.map(|side| side as f32);
                            let line = px(1.0).max(1) as f32;
                            let inside = [line, line, wide - 2.0 * line, high - 2.0 * line];
                            picture.round([0.0, 0.0, wide, high], 6.0 * unit, tone, 0.24);
                            picture.round(inside, 5.0 * unit, palette.panel, 1.0);
                            picture.round(inside, 5.0 * unit, tone, 0.08);
                            picture.paint(dc, area.left, area.top, palette.panel);
                            let words = language.phrase(button.text());
                            text(dc, &tiny, area, words, tone, true);
                        }
                    }
                    None => {}
                }
                write(&plain, bounds, &name, ink);
            }
            Kind::Below => {
                let mut bounds = part(0.0, 10.0);
                let tone = line.gauge.and_then(|(_, color)| color).unwrap_or(quiet);
                if !end.is_empty() {
                    bounds.right = ending(&tiny, bounds, &end, tone) - px(4.0);
                }
                if let Some((share, _)) = line.gauge {
                    let middle = (bounds.top + bounds.bottom) / 2;
                    let track = RECT {
                        left: bounds.right - px(16.0),
                        top: middle - px(1.5),
                        right: bounds.right,
                        bottom: middle - px(1.5) + px(3.0),
                    };
                    let meter = Meter {
                        left: None,
                        shown: share.into(),
                        color: Some(tone),
                        quiet: false,
                    };
                    paint_meter(dc, track, meter, tone, palette, false);
                    bounds.right = track.left - gap;
                }
                if let Some(group) = &line.opens {
                    let side = px(10.0 * zoom);
                    let arrow = arrow(side, state.groups.contains(group), palette);
                    let middle = (bounds.top + bounds.bottom - side) / 2;
                    arrow.paint(dc, bounds.left, middle, palette.panel);
                    bounds.left += side + px(3.0);
                }
                write(&tiny, bounds, &name, quiet);
            }
        }
    }
    if let (Some([top, height]), Some(row)) = (stack.history, state.history) {
        let chart = rows.get(row).and_then(|row| row.history.as_ref());
        if let Some(chart) = chart {
            let area = place([0.0, width], top - scrolled, height);
            let label = (language, &tiny, dpi);
            paint_history(dc, area, chart, color, palette, label);
        }
    }
}

// These need the messages and pictures of Windows.
#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::windows::appearance::Glass as Plain;
    use std::cell::RefCell;
    use std::ptr::null_mut;
    use std::sync::{Arc, Mutex};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetCapture;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    #[test]
    fn the_painted_edge_takes_clicks_but_does_not_speed_up_dwell() {
        let work = Rect {
            x: -1200,
            y: 0,
            width: 1200,
            height: 900,
        };
        for edge in [Edge::Left, Edge::Right] {
            let grown = Geometry::new(work, edge, 96, true, &[true, true], None).grown(work, 1.0);
            let center = grown.window.y + grown.window.height / 2;
            let added = POINT {
                x: if edge == Edge::Left {
                    grown.window.x + grown.window.width - 1
                } else {
                    grown.window.x
                },
                y: center,
            };
            assert_eq!(
                peek_pointer(grown, added, true, false, true, false).0,
                Pointer::Handle
            );
            assert_eq!(
                peek_pointer(grown, added, true, false, false, true).0,
                Pointer::Handle
            );
            assert_eq!(
                peek_pointer(grown, added, false, false, false, false).0,
                Pointer::WakeZone
            );
            let mut handle = Handle::default();
            let start = Instant::now();
            handle.update(true, start, || false);
            let (dwell, keeps_handle) = peek_pointer(grown, added, false, false, true, true);
            assert_eq!(dwell, Pointer::Away);
            assert!(keeps_handle);
            let while_holding = start + std::time::Duration::from_millis(300);
            handle.update(keeps_handle, while_holding, || true);
            let release = while_holding + std::time::Duration::from_millis(200);
            let after_hold = grown.grown(work, handle.value(release));
            assert_eq!(after_hold.window, grown.window);
            assert_eq!(
                peek_pointer(after_hold, added, true, false, false, true).0,
                Pointer::Handle
            );
            let approaches = POINT {
                x: if edge == Edge::Left {
                    work.x + 40
                } else {
                    work.x + work.width - 40
                },
                y: center + 64,
            };
            assert_eq!(
                peek_pointer(grown, approaches, false, false, false, false),
                (Pointer::Away, true)
            );
            assert_eq!(
                peek_pointer(grown, approaches, false, false, true, false),
                (Pointer::Away, false)
            );
        }
    }
    use windows_sys::Win32::Graphics::Gdi::{BitBlt, SRCCOPY};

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

    #[test]
    fn the_dock_takes_the_scale_of_the_display_it_moves_to() {
        use crate::windows::surface::tests::{keep_off_screen, two_displays};
        let dock = Window::new(false, None, |_| {}, |_| {}).unwrap();
        keep_off_screen(dock.popup.window);
        let mut state = dock.popup.state.borrow_mut();
        state.displays = two_displays();
        for (display, dpi) in [("DISPLAY2", 192), ("DISPLAY1", 96)] {
            state.layout.display = Some(display.into());
            state.reflow(dock.popup.window, false);
            assert_eq!(state.dpi, dpi);
        }
    }

    #[test]
    fn a_drag_moves_the_dock_and_is_saved_once_it_ends() {
        use crate::windows::surface::tests::{keep_off_screen, two_displays};
        for (home, expected) in [(None, "DISPLAY2"), (Some("DISPLAY1"), "DISPLAY1")] {
            let told = Arc::new(Mutex::new(Vec::new()));
            let tell = told.clone();
            let dock = Window::new(
                false,
                home.map(str::to_owned),
                |_| {},
                move |event| {
                    if !matches!(event, Event::Seen) {
                        tell.lock().unwrap().push(event);
                    }
                },
            )
            .unwrap();
            let window = dock.popup.window;
            keep_off_screen(window);
            let mut state = dock.popup.state.borrow_mut();
            state.displays = two_displays();
            state.layout.all_displays = home.is_some();
            state.hover.hold();
            state.reflow(window, false);
            let first = state.geometry.unwrap().window;
            let start = POINT {
                x: first.x + 30,
                y: first.y + 40,
            };
            let grab = Grab::new(state.geometry.unwrap(), 30, 40);
            let hold = || Drag {
                start,
                grab,
                at: None,
            };
            state.drag = Some(hold());
            // A press that hardly moves stays a click.
            let near = POINT {
                x: start.x + 2,
                y: start.y + 2,
            };
            assert!(!state.follow(window, near) && !state.dragging());

            let there = state.displays.iter().find(|item| item.matches("DISPLAY2"));
            let work = there.unwrap().work;
            let far = POINT {
                x: work.x + work.width - 5,
                y: work.y + work.height,
            };
            assert!(state.follow(window, far));
            let spot = state.spot().unwrap();
            assert_eq!(spot.display.preferred_id(), expected);
            assert_eq!(spot.place.offset, 10_000);
            // Windows took the pointer away, so the dock goes back.
            state.cancel_drag(window);
            assert_eq!(state.geometry.unwrap().window, first);
            assert!(told.lock().unwrap().is_empty());

            state.drag = Some(hold());
            state.follow(window, far);
            let last = state.geometry.unwrap().window;
            assert!(state.drop_dock(window) && !state.drop_dock(window));
            let told = told.lock().unwrap();
            let [Event::Moved(moved)] = told.as_slice() else {
                panic!("{told:?}");
            };
            // In the middle it floats, and stays open with every choice of visibility.
            state.drag = Some(hold());
            let middle = POINT {
                x: last.x - 600,
                y: work.y + work.height / 2,
            };
            state.follow(window, middle);
            assert!(state.floats() && !state.folds());
            state.cancel_drag(window);
            assert!(!state.floats() && state.folds());
            let mut saved = Layout {
                all_displays: home.is_some(),
                ..Layout::default()
            };
            saved.apply(moved);
            assert_eq!(saved, state.layout);
            state.hover.hold();
            state.reflow(window, false);
            assert_eq!(state.geometry.unwrap().window, last);
        }
    }

    #[test]
    fn a_drag_that_ends_early_gives_the_pointer_back() {
        use crate::windows::surface::tests::{keep_off_screen, two_displays};
        let mut dock = Window::new(false, None, |_| {}, |_| {}).unwrap();
        let window = dock.popup.window;
        keep_off_screen(window);
        let press = |dock: &Window| {
            let mut state = dock.popup.state.borrow_mut();
            state.displays = two_displays();
            let start = POINT { x: 0, y: 0 };
            let work = state.displays[0].work;
            let dock = Geometry::new(work, Edge::Right, 96, false, &[true], None);
            state.drag = Some(Drag {
                start,
                grab: Grab::new(dock, 0, 0),
                at: None,
            });
            capture_pointer(window);
        };
        let held = || unsafe { GetCapture() } == window;
        press(&dock);
        assert!(held());
        unsafe { SendMessageW(window, WM_CANCELMODE, 0, 0) };
        assert!(!held());
        press(&dock);
        let layout = Layout {
            all_displays: true,
            ..Layout::default()
        };
        let readouts = Readouts {
            glass: Plain::SOLID,
            scope: None,
            cells: Vec::new(),
            language: Language::English,
            palette: Palette::for_dark(true),
            text_size: Default::default(),
        };
        let root = tempfile::tempdir().unwrap();
        let motion = rail_motion::Style {
            numbers: Default::default(),
            compact: Default::default(),
            currency: crate::windows::currency::Settings::open(root.path()).display(),
            show_used: false,
        };
        dock.update(&layout, readouts, motion);
        assert!(dock.popup.state.borrow().drag.is_none() && !held());
    }

    #[test]
    fn review_a_the_dock_stops_checking_the_pointer_while_the_session_is_locked() {
        use crate::windows::surface::tests::{keep_off_screen, two_displays};
        let dock = Window::new(false, Some("DISPLAY1".into()), |_| {}, |_| {}).unwrap();
        let window = dock.popup.window;
        keep_off_screen(window);
        {
            let mut state = dock.popup.state.borrow_mut();
            state.displays = two_displays();
            state.reflow(window, false);
            assert!(state.geometry.is_some() && state.hover.auto_hides());
            state.schedule_hover(window, Instant::now());
        }
        let scheduled = || crate::windows::surface::looks_for_pointer(window);
        assert!(scheduled());
        unsafe { SendMessageW(window, WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK as usize, 0) };
        assert!(!scheduled());
        unsafe { SendMessageW(window, WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK as usize, 0) };
        assert!(scheduled());
    }

    #[test]
    fn one_timer_looks_for_the_pointer_for_every_dock() {
        use crate::windows::surface::tests::{keep_off_screen, two_displays};
        let docks = ["DISPLAY1", "DISPLAY2"].map(|home| {
            let dock = Window::new(false, Some(home.into()), |_| {}, |_| {}).unwrap();
            keep_off_screen(dock.popup.window);
            let mut state = dock.popup.state.borrow_mut();
            state.displays = two_displays();
            state.layout.all_displays = true;
            state.reflow(dock.popup.window, false);
            assert!(state.geometry.is_some() && state.hover.auto_hides());
            state.schedule_hover(dock.popup.window, Instant::now());
            drop(state);
            dock
        });
        let timers = || {
            let mut timers = std::collections::BTreeSet::new();
            let end = Instant::now() + std::time::Duration::from_millis(400);
            while Instant::now() < end {
                let mut message = MSG::default();
                let filter = (WM_TIMER, WM_TIMER);
                while unsafe {
                    PeekMessageW(&mut message, null_mut(), filter.0, filter.1, PM_REMOVE)
                } != 0
                {
                    timers.insert((message.hwnd as usize, message.wParam));
                    unsafe { DispatchMessageW(&message) };
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            timers.len()
        };
        assert_eq!(timers(), 1);
        drop(docks);
        // It ends with the last dock.
        timers();
        assert_eq!(timers(), 0);
    }

    #[test]
    fn a_dock_that_could_not_be_drawn_is_tried_again() {
        let dock = Window::new(false, None, |_| {}, |_| {}).unwrap();
        let window = dock.popup.window;
        // Without this style, Windows refuses the picture.
        let layered = |on: bool| unsafe {
            let style = GetWindowLongPtrW(window, GWL_EXSTYLE) & !(WS_EX_LAYERED as isize);
            let style = style | if on { WS_EX_LAYERED as isize } else { 0 };
            SetWindowLongPtrW(window, GWL_EXSTYLE, style);
        };
        layered(false);
        {
            let mut state = dock.popup.state.borrow_mut();
            // Windows draws no picture for a window that is kept off the screen, but these displays
            // are far from it too.
            state.displays = crate::windows::surface::tests::two_displays();
            state.data = Some(Readouts {
                glass: Plain::SOLID,
                scope: None,
                cells: Vec::new(),
                language: Language::English,
                palette: Palette::for_dark(true),
                text_size: Default::default(),
            });
            state.reflow(window, false);
            assert!(state.geometry.is_none());
        }
        let retry = || unsafe { SendMessageW(window, WM_TIMER, RETRY_TIMER, 0) };
        // Each try in vain waits longer for the next one.
        let waits = [2, 4, 8, 16, 32, 64, 128, 256, 256].map(|seconds| {
            let wait = dock.popup.state.borrow().retry_ms();
            retry();
            (seconds * 1_000, wait)
        });
        assert!(waits.iter().all(|(expected, wait)| expected == wait));
        layered(true);
        assert_ne!(
            unsafe { KillTimer(window, RETRY_TIMER) },
            0,
            "a retry waits"
        );
        retry();
        assert!(dock.popup.state.borrow().geometry.is_some());
        assert_eq!(dock.popup.state.borrow().retry_ms(), RETRY_MS);
        assert_eq!(unsafe { KillTimer(window, RETRY_TIMER) }, 0);
    }

    #[test]
    fn the_arc_of_a_running_tool_turns_only_while_the_rail_shows_it() {
        use super::super::items::{cells, tests::style};
        use crate::windows::surface::tests::{keep_off_screen, two_displays};
        use crate::windows::surface_facts::tests::with_facts;
        use windows_sys::Win32::System::Power::POWERBROADCAST_SETTING;
        let dock = Window::new(false, None, |_| {}, |_| {}).unwrap();
        let window = dock.popup.window;
        keep_off_screen(window);
        let mut state = dock.popup.state.borrow_mut();
        state.displays = two_displays();
        state.items = vec![Item::QUOTA];
        state.layout.items = Some(state.items.clone());
        let cells = with_facts(None, |facts| {
            cells(&state.items, facts, &style(false, false)).cells
        });
        state.data = Some(Readouts {
            glass: Plain::SOLID,
            scope: None,
            cells,
            language: Language::English,
            palette: Palette::for_dark(true),
            text_size: Default::default(),
        });
        state.reflow(window, false);
        // Only the handle is on the screen.
        assert!(!state.has_arc() && !state.turning);
        state.hover.hold();
        state.reflow(window, false);
        assert!(state.has_arc());
        assert_eq!(state.turning, client_animations_enabled());
        let picture = |state: &State| {
            let (geometry, data) = (state.geometry.unwrap(), state.data.as_ref().unwrap());
            state.picture(geometry, data).unwrap().0.pixels().to_vec()
        };
        let first = picture(&state);
        state.turn = 1;
        assert_ne!(picture(&state), first);
        for running in [false, true] {
            state.data.as_mut().unwrap().cells[0].running = running;
            state.reflow(window, false);
            assert_eq!(state.has_arc(), running);
            assert_eq!(state.turning, running && client_animations_enabled());
        }
        drop(state);

        let turning = || dock.popup.state.borrow().turning;
        let turns = turning();
        let send = |message, wparam, lparam| {
            unsafe { SendMessageW(window, message, wparam, lparam) };
        };
        // Nobody sees it while the computer is locked or the displays are off.
        send(WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK as usize, 0);
        assert!(!turning());
        send(WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK as usize, 0);
        assert_eq!(turning(), turns);
        let mut display = POWERBROADCAST_SETTING::default();
        for on in [false, true] {
            display.Data = [on.into()];
            let setting = (&raw const display) as isize;
            send(WM_POWERBROADCAST, PBT_POWERSETTINGCHANGE as usize, setting);
            assert_eq!(turning(), turns && on);
        }

        // Without this style, Windows refuses the picture.
        let style = unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) };
        unsafe { SetWindowLongPtrW(window, GWL_EXSTYLE, style & !(WS_EX_LAYERED as isize)) };
        send(WM_TIMER, TURN_TIMER, 0);
        assert!(!turning());
        // The next try waits.
        assert_eq!(unsafe { KillTimer(window, TURN_TIMER) }, 0);
        assert_ne!(unsafe { KillTimer(window, RETRY_TIMER) }, 0);
    }

    /// A point in this part of the width and on this line of the card.
    fn on_card(state: &State, part: i32, line: usize) -> POINT {
        let geometry = state.geometry.unwrap();
        let (card, stack) = (geometry.card.unwrap(), state.stack().unwrap());
        let middle = match line.checked_sub(1) {
            None => stack.head.height() / 2.0,
            Some(row) => {
                let spot = stack.spots[row];
                spot.top + spot.height / 2.0 - state.scrolled as f32
            }
        };
        POINT {
            x: geometry.window.x + card.x + card.width * part / 10,
            y: geometry.window.y + card.y + stack::TOP + middle as i32,
        }
    }

    #[test]
    fn a_click_in_a_card_switches_the_models_and_the_unit() {
        use super::super::cards::Line;
        use super::super::items::{cells, tests::style};
        use crate::windows::surface::tests::{keep_off_screen, two_displays};
        use crate::windows::surface_facts::tests::with_facts;
        let told = Arc::new(Mutex::new(Vec::<Event>::new()));
        let tell = told.clone();
        let tell = move |event| tell.lock().unwrap().push(event);
        let dock = Window::new(false, None, |_| {}, tell).unwrap();
        let window = dock.popup.window;
        keep_off_screen(window);
        let mut state = dock.popup.state.borrow_mut();
        state.displays = two_displays();
        state.items = vec![
            Item::TODAY,
            Item::LiveRate {
                per_minute: false,
                all_devices: false,
            },
        ];
        state.layout.items = Some(state.items.clone());
        let mut cells = with_facts(None, |facts| {
            cells(&state.items, facts, &style(false, false)).cells
        });
        cells[0].models = vec![Line::from("gpt-5.4".to_owned()); 9];
        cells[1].rows = vec![Line {
            switches: true,
            ..Line::from("42 tok/s".to_owned())
        }];
        state.data = Some(Readouts {
            glass: Plain::SOLID,
            scope: None,
            cells,
            language: Language::English,
            palette: Palette::for_dark(true),
            text_size: Default::default(),
        });
        let open = |state: &mut State, card| {
            state.hover.view = View::Card(card);
            state.reflow(window, false);
        };
        open(&mut state, 0);
        let tools = state.geometry.unwrap().card.unwrap();
        for (part, line) in [(2, 0), (8, 1)] {
            let point = on_card(&state, part, line);
            assert!(!state.switch(window, point) && !state.models);
        }
        let point = on_card(&state, 8, 0);
        assert!(state.switch(window, point) && state.models);
        let models = state.geometry.unwrap().card.unwrap();
        // The switch stays under the pointer while the card grows.
        assert!(models.height > tools.height && models.y == tools.y);
        assert!(state.switch(window, point) && !state.models);

        open(&mut state, 1);
        let point = on_card(&state, 5, 1);
        assert!(state.switch(window, point));
        assert!(matches!(
            told.lock().unwrap().last(),
            Some(Event::Unit { per_minute: true })
        ));

        // Codex gets another account only with the button itself, also when its name is long.
        for name in ["Work", "a.very.long.address.of.an.account@example.com"] {
            let account = |in_use| Line {
                value: "Plus".into(),
                in_use: Some(in_use),
                ..Line::from(name.to_owned())
            };
            let button = InUse::Switch(Cli::Codex, 7, Button::Switch);
            state.data.as_mut().unwrap().cells[1].rows =
                vec![account(InUse::Current), account(button)];
            open(&mut state, 1);
            let count = told.lock().unwrap().len();
            for (part, line) in [(1, 1), (5, 1), (9, 1), (1, 2)] {
                let point = on_card(&state, part, line);
                assert!(!state.switch(window, point), "{part} {line}");
            }
            let row = on_card(&state, 1, 2);
            let on = |x| POINT { x, ..row };
            let card = state.geometry.unwrap();
            let left = card.window.x + card.card.unwrap().x;
            let hits: Vec<_> = (left..left + card.card.unwrap().width)
                .filter(|&x| state.switch_button(1, on(x)).unwrap().1)
                .collect();
            // It stands behind the name and before the plan.
            assert!(hits.len() > 30 && hits[0] > row.x);
            assert!(*hits.last().unwrap() < left + card.card.unwrap().width - 40);
            assert_eq!(state.switch_button(1, row), Some(((Cli::Codex, 7), false)));
            assert_eq!(state.switch_button(0, on(hits[0])), None);
            assert_eq!(told.lock().unwrap().len(), count);
            assert!(state.switch(window, on(hits[5])));
            assert!(matches!(
                told.lock().unwrap().last(),
                Some(Event::Account(Cli::Codex, 7))
            ));
        }
    }

    #[test]
    fn a_long_card_scrolls_and_opens_the_subagents_of_a_session() {
        use super::super::items::{cells, tests::style};
        use crate::windows::surface::tests::{keep_off_screen, two_displays};
        use crate::windows::surface_facts::tests::with_facts;
        let dock = Window::new(false, None, |_| {}, |_| {}).unwrap();
        let window = dock.popup.window;
        keep_off_screen(window);
        let mut state = dock.popup.state.borrow_mut();
        state.displays = two_displays();
        state.items = vec![Item::TODAY];
        state.layout.items = Some(state.items.clone());
        let mut cells = with_facts(None, |facts| {
            cells(&state.items, facts, &style(false, false)).cells
        });
        let group = || Some("group".to_owned());
        // Too many for one card: 36 rows of 21 points, four of them in a closed group.
        cells[0].rows = (0..40)
            .map(|index| Line {
                kind: if index == 5 { Kind::Below } else { Kind::Plain },
                opens: group().filter(|_| index == 5),
                within: group().filter(|_| (6..10).contains(&index)),
                ..Line::from(format!("Row {index}"))
            })
            .collect();
        state.data = Some(Readouts {
            glass: Plain::SOLID,
            scope: None,
            cells,
            language: Language::English,
            palette: Palette::for_dark(true),
            text_size: Default::default(),
        });
        state.hover.view = View::Card(0);
        state.reflow(window, false);
        let drawn = |state: &State, name| {
            let geometry = state.geometry.unwrap();
            let drawn = state
                .picture(geometry, state.data.as_ref().unwrap())
                .unwrap();
            let size = (geometry.window.width, geometry.window.height);
            crate::windows::surface::tests::picture(name, size, |dc| unsafe {
                BitBlt(dc, 0, 0, size.0, size.1, drawn.0.dc, 0, 0, SRCCOPY);
            })
        };
        let height = state.geometry.unwrap().card.unwrap().height;
        assert_eq!(height, stack::TOP + stack::MOST + stack::BOTTOM);
        let top = drawn(&state, "dock-scroll-top");
        let last = |state: &State| state.stack().unwrap().tall() - stack::MOST;
        let shut = last(&state);
        state.scroll_card(window, 30);
        assert_eq!(state.scrolled, 30);
        assert_ne!(top, drawn(&state, "dock-scroll-end"));
        assert_eq!(state.line_at(on_card(&state, 5, 4)), Some(4));
        assert_eq!(state.line_at(on_card(&state, 5, 0)), Some(0));

        let point = on_card(&state, 5, 6);
        assert!(state.switch(window, point));
        assert!(last(&state) > shut && state.scrolled == 30);
        drawn(&state, "dock-scroll-open");
        state.scroll_card(window, 9_000);
        assert_eq!(state.scrolled, last(&state));
        assert_eq!(state.geometry.unwrap().card.unwrap().height, height);
        state.scroll_card(window, -9_000);
        assert_eq!(state.scrolled, 0);
        state.scroll_card(window, 30);
        // It closes again, and the card doesn't end above its last row.
        let point = on_card(&state, 5, 6);
        assert!(state.switch(window, point));
        assert_eq!((last(&state), state.scrolled), (shut, 30));
        let point = on_card(&state, 5, 9);
        assert!(!state.switch(window, point));
    }

    #[test]
    fn the_app_hears_when_the_rail_can_be_seen_and_nothing_counts_while_it_is_closed() {
        use super::super::items::{cells, tests::style};
        use crate::windows::surface::tests::{keep_off_screen, two_displays};
        use crate::windows::surface_facts::tests::with_facts;
        use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
        let told = Arc::new(AtomicUsize::new(0));
        let tell = told.clone();
        let dock = Window::new(
            false,
            None,
            |_| {},
            move |event| {
                assert!(matches!(event, Event::Seen));
                tell.fetch_add(1, Relaxed);
            },
        )
        .unwrap();
        let window = dock.popup.window;
        keep_off_screen(window);
        let mut state = dock.popup.state.borrow_mut();
        state.displays = two_displays();
        state.items = vec![Item::RECENT];
        state.layout.items = Some(state.items.clone());
        let cells = with_facts(None, |facts| {
            cells(&state.items, facts, &style(false, false)).cells
        });
        state.data = Some(Readouts {
            glass: Plain::SOLID,
            scope: None,
            cells,
            language: Language::English,
            palette: Palette::for_dark(true),
            text_size: Default::default(),
        });
        let mut show = |view| {
            state.hover.view = view;
            state.reflow(window, false);
            (state.seen, state.counting, told.load(Relaxed))
        };
        let before = show(View::Peek);
        assert!(!before.0 && !before.1);
        assert_eq!(show(View::Rail), (true, false, before.2 + 1));
        assert_eq!(show(View::Card(0)), (true, true, before.2 + 1));
        assert_eq!(show(View::Peek), (false, false, before.2 + 2));
    }

    #[test]
    fn full_cards_draw_with_their_states_shares_and_curve() {
        use super::super::items::{cells, tests::style};
        use crate::live_rate::{Counters, ModelCounters, Tracker};
        use crate::session_activity::{Context, Live};
        use crate::usage::{HomeSession, Session};
        use crate::windows::surface::tests::{keep_off_screen, two_displays};
        use crate::windows::surface_facts::{Details, Facts, tests::with_facts};
        use chrono::{TimeDelta, Utc};
        use std::time::Duration;

        let session = |tool: Tool, title: &str, minutes: i64, state, cache: bool| {
            let at = Utc::now() - TimeDelta::minutes(minutes);
            let session = serde_json::json!({
                "tool": tool,
                "id": title,
                "last_active_ms": at.timestamp_millis(),
                "tokens": {"input": 123_456, "output": 0, "cache_read": 0, "cache_write": 0, "reasoning": 0},
                "models": {},
            });
            let session: Session = serde_json::from_value(session).unwrap();
            let live = Live {
                state,
                finished: state == Activity::Idle,
                context: (!cache).then_some(Context {
                    tokens: 1_800 * minutes as u64,
                    window: 200_000,
                }),
                cache: Some(crate::session_activity::PromptCache {
                    used_ms: (Utc::now() - TimeDelta::minutes(1)).timestamp_millis(),
                    seconds: 300,
                }),
                ..Live::default()
            };
            let mut row = HomeSession::fixture(&session, Default::default(), live);
            row.title = Some(title.into());
            row.set_test_model("claude-opus-4-5");
            row
        };
        let sessions = [
            session(
                Tool::Claude,
                "Match the cards of the dock with their long names",
                2,
                Activity::Running,
                false,
            ),
            session(
                Tool::Codex,
                "Answer the question",
                9,
                Activity::Waiting,
                false,
            ),
            session(Tool::Claude, "Write the notes", 3, Activity::Idle, false),
            session(Tool::Claude, "An older one", 200, Activity::Idle, true),
        ];
        let mut rates = Tracker::default();
        let mut counters = ModelCounters::default();
        let now = Instant::now();
        rates.observe(counters.clone(), now);
        for (step, tokens) in [100, 900, 300, 1_400, 700].into_iter().enumerate() {
            for (tool, model) in [(Tool::Claude, "claude-opus-4-5"), (Tool::Codex, "gpt-5.4")] {
                let entry: &mut Counters = counters.entry((tool, model.into())).or_default();
                entry.timed_tokens += tokens;
                entry.timed_output_tokens += tokens / 4;
                entry.total_duration_ms += 4_000;
            }
            rates.observe(
                counters.clone(),
                now + Duration::from_millis(100 * step as u64),
            );
        }
        let dock = Window::new(false, None, |_| {}, |_| {}).unwrap();
        let window = dock.popup.window;
        keep_off_screen(window);
        let mut state = dock.popup.state.borrow_mut();
        state.displays = two_displays();
        state.items = vec![
            Item::RECENT,
            Item::limits(Provider::CLAUDE),
            Item::LiveRate {
                per_minute: false,
                all_devices: false,
            },
            Item::TODAY,
        ];
        state.layout.items = Some(state.items.clone());
        let mut draw = |name: &str, card, sessions: &[HomeSession], models| {
            let mut cells = with_facts(None, |facts| {
                let details = Details {
                    sessions,
                    rates: &rates,
                    ..facts.details
                };
                let facts = Facts { details, ..*facts };
                cells(&state.items, &facts, &style(false, false)).cells
            });
            cells[3].models = cells[3].rows.clone();
            cells[3].models.truncate(1);
            state.models = models;
            state.data = Some(Readouts {
                glass: Plain::SOLID,
                scope: None,
                cells,
                language: Language::English,
                palette: Palette::for_dark(true),
                text_size: Default::default(),
            });
            state.hover.view = View::Card(card);
            state.reflow(window, false);
            let geometry = state.geometry.unwrap();
            let drawn = state
                .picture(geometry, state.data.as_ref().unwrap())
                .unwrap();
            let size = (geometry.window.width, geometry.window.height);
            crate::windows::surface::tests::picture(name, size, |dc| unsafe {
                BitBlt(dc, 0, 0, size.0, size.1, drawn.0.dc, 0, 0, SRCCOPY);
            })
        };
        for (card, name) in [(0, "sessions"), (1, "limits")] {
            let states = draw(&format!("dock-full-{name}"), card, &sessions, false);
            assert_ne!(states, draw("dock-full-quiet", card, &[], false));
        }
        let rate = draw("dock-full-rate", 2, &sessions, false);
        assert!(rate.iter().collect::<std::collections::BTreeSet<_>>().len() > 20);
        let tools = draw("dock-full-tools", 3, &sessions, false);
        assert_ne!(tools, draw("dock-full-models", 3, &sessions, true));
    }

    #[test]
    fn a_waiting_session_rings_its_provider_and_fades() {
        let palette = Palette::for_dark(true);
        let ring = |waiting, turn: Option<u8>| {
            ring(42, Some(50.0), waiting, turn, Provider::CLAUDE, palette)
        };
        // It keeps its full strength without animations.
        let waiting = ring(true, None);
        assert_eq!(waiting, ring(true, Some(0)));
        assert_eq!(waiting, ring(true, Some(PULSE_STEPS)));
        assert_ne!(waiting, ring(true, Some(PULSE_STEPS / 2)));
        assert_ne!(waiting, ring(false, None));
        assert_ne!(waiting, ring(false, Some(0)));
    }

    /// A dock from before new ones began with the limits.
    fn three_rows() -> Layout {
        serde_json::from_str("{}").unwrap()
    }

    /// Draws the rail with the card of `active` open, and the history of its first row.
    fn dock(
        name: &str,
        layout: Layout,
        dpi: u32,
        [active, first]: [usize; 2],
        opened: Option<bool>,
    ) -> Vec<[u8; 3]> {
        use super::super::items::{cells, tests::style};
        use crate::desktop_ui::Compact;
        use crate::windows::surface_facts::{Facts, tests::with_facts};
        let work = Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1040,
        };
        let items = layout.items();
        let style = style(false, layout.items.is_none());
        let quota =
            opened.map(|_| crate::windows::limit_history::tests::weekly(chrono::Utc::now()));
        let named = |language: &Language| name.ends_with(&format!("-{}", language.tag()));
        let language = Language::CHOICES
            .into_iter()
            .find(named)
            .unwrap_or_default();
        let compact = Compact {
            language,
            ..Compact::default()
        };
        let cells = with_facts(None, |facts| {
            let quotas = quota.as_ref().map_or(facts.quotas, std::slice::from_ref);
            let facts = Facts {
                quotas,
                compact,
                ..*facts
            };
            cells(&items, &facts, &style).cells
        });
        let first_history = cells[active].rows.iter();
        let first_history = first_history.clone().position(|row| row.history.is_some());
        let rows: Vec<_> = cells[active].rows.iter().collect();
        let tall = |open: Option<usize>| {
            let stack = Stack::new(Head::of(&cells[active]), &rows, open, 1.0);
            stack.tall().min(stack::MOST)
        };
        let shown = first_history.filter(|_| opened == Some(true));
        let geometry = Geometry::new(
            work,
            layout.edge,
            layout.scales(dpi, work, layout.edge),
            false,
            &layout.rings(),
            Some(tall(first_history.filter(|_| opened.is_some()))),
        )
        .beside(active.saturating_sub(first), tall(shown));
        let mut state = State::new(false, None, Box::new(|_| {}), Box::new(|_| {}));
        state.layout = layout;
        state.items = items;
        state.first = first;
        state.hover.view = View::Card(active);
        state.history = shown;
        state.data = Some(Readouts {
            glass: Plain::SOLID,
            scope: None,
            cells,
            language,
            palette: Palette::for_dark(!name.contains("light")),
            text_size: Default::default(),
        });
        let data = state.data.as_ref().unwrap();
        let size = (geometry.window.width, geometry.window.height);
        let (mut drawn, _) = state.picture(geometry, data).unwrap();
        for [blue, green, red, alpha] in drawn.pixels_mut() {
            // The transparent parts show the desktop behind them.
            for part in [blue, green, red] {
                assert!(*part <= *alpha);
                *part += (255 - *alpha) / 2;
            }
        }
        let picture = crate::windows::surface::tests::picture(name, size, |dc| unsafe {
            BitBlt(dc, 0, 0, size.0, size.1, drawn.dc, 0, 0, SRCCOPY);
        });
        let colors: std::collections::BTreeSet<_> = picture.iter().collect();
        assert!(colors.len() > 20, "{name} has text and marks");
        picture
    }

    #[test]
    fn the_texts_fit_the_rail_and_the_card_in_every_language() {
        // While other tests draw, Windows can measure a font with wider letters for a moment.
        let mut long = Vec::new();
        let fits = (0..4).any(|_| {
            long = texts_without_room();
            long.is_empty()
        });
        assert!(fits, "{long:#?}");
    }

    fn texts_without_room() -> Vec<String> {
        use super::super::{
            cards::{breakdown, tool_parts},
            items::{Detail, cells, tests},
        };
        use crate::desktop_ui::Compact;
        use crate::usage::Tool;
        use crate::windows::limit_readings::{self, Window};
        use crate::windows::surface_facts::{Facts, tests::with_facts};
        use chrono::{TimeDelta, Utc};

        let font = |points: f32, weight| Font::new(points as i32, weight);
        let [caption, detail, figure] = [font(9.0, 400), font(9.5, 400), font(30.0, 600)];
        let mono = |points, weight| Font::mono(points, weight);
        let [tiny, small, row, title] = [9, 10, 11, 12].map(|points| mono(points, 400));
        let strong = mono(10, 600);
        let long = RefCell::new(Vec::new());
        let fits = |language, width: i32, room: i32, text: &str| {
            if width > room {
                let mut long = long.borrow_mut();
                long.push(format!("{language:?}: {text} is {width} of {room}"));
            }
        };
        let check = |language, font: &Font, room: i32, text: &str| {
            fits(language, font.measure_width(text).unwrap(), room, text);
        };
        let check_line = |language, line: &Line| {
            // The fonts of the text and of what stands at its end, and the room for both.
            let (font, end, room) = match line.kind {
                Kind::Plain => (&row, &row, 252),
                Kind::Part => (&row, &row, 252 - 22 - 39),
                Kind::Figure | Kind::Total => (&figure, &small, 252),
                Kind::Caption => (&small, &small, 252),
                Kind::Section => (&strong, &small, 252),
                Kind::Window => (&small, &small, 120),
                Kind::Tile => (&tiny, &tiny, 104),
                Kind::Reading => (&small, &small, 118 - 11),
                Kind::Rate => (&figure, &small, 134),
                Kind::Below => (&tiny, &tiny, 252 - 13),
                Kind::Plot => (&tiny, &tiny, 252),
                Kind::Strip => (&small, &small, 252 / 6),
                Kind::Task => (&small, &small, 252 - 20),
                Kind::Device => (&title, &small, 252),
                Kind::Quiet => (&title, &title, 252),
                Kind::Bar => return,
                Kind::Amounts | Kind::Stats => {
                    let columns = line.pairs.len() as i32;
                    let amounts = line.kind == Kind::Amounts;
                    let mut taken = 0;
                    for (index, (name, value, _)) in line.pairs.iter().enumerate() {
                        let large = mono(if amounts && index == 0 { 21 } else { 12 }, 600);
                        let value = large.measure_width(value).unwrap();
                        taken += small.measure_width(name).unwrap() + value + 6;
                        if !amounts {
                            check(language, &small, 252 / columns - 11, name);
                        }
                    }
                    if amounts {
                        fits(language, taken, 252, &line.whole());
                    }
                    return;
                }
            };
            let now = Utc::now();
            let (text, value) = (line.label(language, now), line.end(language, now));
            let mut width = font.measure_width(&text).unwrap();
            if !matches!(line.kind, Kind::Tile | Kind::Rate) && !value.is_empty() {
                width += 4 + end.measure_width(&value).unwrap();
            }
            fits(language, width, room, &line.whole());
            check(language, &tiny, room, &line.note);
            if let Some((end, reset)) = line.resets {
                let reset = crate::windows::limits_view::reset_text(language, end, reset, now);
                check(language, &tiny, room, &reset);
            }
        };
        let (rail, card) = (64 - 8, 252);
        let reset = Some(Utc::now() + TimeDelta::days(20));
        let spent = Window::timed(300, 100.0, reset);
        let quotas = [Provider::CODEX, Provider::CLAUDE, Provider::CLAUDE]
            .map(|provider| limit_readings::tests::quota(provider, vec![spent.clone()]));
        let mut items = tests::every_item();
        for detail in [Detail::Tools, Detail::Rate] {
            items.push(Item::Sessions {
                running_only: true,
                by_tool: false,
                detail,
            });
        }
        for language in Language::CHOICES {
            let compact = Compact {
                language,
                ..Compact::default()
            };
            let style = tests::style(false, false);
            for (quotas, empty) in [(&quotas[..], false), (&[], false), (&[], true)] {
                let cells = with_facts(None, |facts| {
                    let mut facts = Facts {
                        quotas,
                        compact,
                        ..*facts
                    };
                    if empty {
                        facts.usage.snapshot = None;
                        facts.usage.lifetime = None;
                    }
                    cells(&items, &facts, &style).cells
                });
                for cell in &cells {
                    check(language, &caption, rail, cell.caption);
                    check(
                        language,
                        &detail,
                        rail,
                        cell.detail.as_deref().unwrap_or(""),
                    );
                    let marked = cell.provider.is_some() || cell.system.is_some();
                    let logo = if marked { 20 } else { 0 };
                    let beside = |text: &str| match text {
                        "" => 0,
                        text => small.measure_width(text).unwrap() + 8,
                    };
                    let switch = ["Tools", "Models"].map(|name| beside(language.phrase(name)) + 10);
                    let taken = match cell.models.is_empty() {
                        true => beside(&cell.note),
                        false => switch.iter().sum(),
                    };
                    check(language, &title, card - logo - taken, &cell.title);
                    for line in cell.rows.iter().chain(&cell.models) {
                        // The names of sessions and models can end in dots.
                        let named = line.state.is_some() || line.mark.is_some();
                        if !named {
                            check_line(language, line);
                        }
                    }
                }
            }
            let counts = std::array::from_fn::<_, { Tool::ALL.len() }, _>(|_| 12_345_678);
            let parts = tool_parts(counts, Palette::for_dark(true));
            for line in breakdown(parts, compact) {
                check_line(language, &line);
            }
            let phrase = |text| language.phrase(text);
            check(language, &caption, rail, phrase("Empty"));
            check(language, &small, card, phrase("Remaining over time"));
            let note = phrase("History starts with successful readings.");
            for note in lines_of(note, &small, card) {
                check(language, &small, card, note);
            }
            let [today, none] = ["Today", "Insufficient data"].map(phrase);
            let days = format!("{} {today} · {none}", phrase("Daily quota usage"));
            check(language, &small, card, &days);
        }
        long.into_inner()
    }

    #[test]
    fn rails_and_cards_draw_off_screen_at_every_scale_without_leaking() {
        use super::super::items::tests::every_item;
        use crate::windows::surface::tests::handles;

        let custom = || Layout {
            items: Some(every_item()),
            ..Layout::default()
        };
        dock("dock-first-rows", three_rows(), 96, [2, 0], None);
        for name in ["dock-history", "dock-history-light"] {
            let open = dock(name, three_rows(), 144, [2, 0], Some(true));
            assert_ne!(
                open,
                dock("dock-shut", three_rows(), 144, [2, 0], Some(false))
            );
        }
        for (dpi, percent) in [(96, 100), (144, 150), (192, 200), (288, 300)] {
            let name = format!("dock-custom-{percent}");
            dock(&name, custom(), dpi, [0, 0], None);
        }
        let top = dock("dock-top", custom(), 288, [1, 0], None);
        let scrolled = dock("dock-scrolled", custom(), 288, [1, 5], None);
        assert_ne!(top, scrolled);
        for index in 0..every_item().len() {
            dock(
                &format!("dock-card-{index}"),
                custom(),
                96,
                [index, 0],
                None,
            );
        }
        for language in [Language::Japanese, Language::Portuguese, Language::Spanish] {
            let named = |card: &str| format!("dock-{card}-{}", language.tag());
            assert_ne!(top, dock(&named("top"), custom(), 288, [1, 0], None));
            let open = Some(true);
            dock(&named("history"), three_rows(), 96, [2, 0], open);
        }
        let before = handles();
        for _ in 0..100 {
            dock("dock-repeat", custom(), 96, [0, 0], None);
        }
        let after = handles();
        // Each picture uses eight objects. Other tests hold a few of their own.
        assert!(after[0] < before[0] + 100, "{before:?} to {after:?}");
    }
}
