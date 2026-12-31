use super::{Content, Event, ICON_SIZE, Layout, Position, Readout, Trigger, dimensions, placement};
use crate::windows::{
    BenchmarkEvent, composition, emit_benchmark,
    native::{HWND, NO_WINDOW},
    surface::{
        Display, Font, HDC, Handler, Message, POINT, Popup, RECT, Rect, button_held,
        capture_pointer, cursor, displays, drag_distance, fill, follow_pointer, fullscreen, hide,
        invalidate, is_none, kill_timer, label_window, paint, place, px, rect, release_pointer,
        round, select_display, set_timer, taskbar, text,
    },
};

const TITLE: &str = "Token Monitor Floating Bubble";
const DRAG_TIMER: usize = 1;
const HOVER_TIMER: usize = 2;
const HOVER_DELAY_MS: u32 = 250;
const DRAWING_HEIGHT: i32 = 24;
const DRAWING_PADDING: i32 = 8;

pub(super) struct Window {
    _events: fullscreen::Watch,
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
    label: String,
    width: Option<(u32, i32)>,
    size_pending: bool,
    displays: Vec<Display>,
    target: Option<usize>,
    bounds: Option<Rect>,
    dpi: u32,
    fullscreen: HWND,
    keep_above_taskbar: bool,
    press: Option<Press>,
    hovered: bool,
    action: Box<dyn Fn(Event) + Send>,
    benchmark: bool,
}

impl Window {
    pub(super) fn new(benchmark: bool, action: impl Fn(Event) + Send + 'static) -> Option<Self> {
        let capture =
            benchmark && std::env::var_os("TOKEN_MONITOR_BENCHMARK_BUBBLE_CAPTURE").is_some();
        let popup = Popup::surface(
            "TokenMonitorRustBubble",
            TITLE,
            false,
            capture,
            State {
                layout: Layout::default(),
                data: None,
                label: String::new(),
                width: None,
                size_pending: false,
                displays: displays(),
                target: None,
                bounds: None,
                dpi: 96,
                fullscreen: NO_WINDOW,
                keep_above_taskbar: false,
                press: None,
                hovered: false,
                action: Box::new(action),
                benchmark,
            },
        )?;
        let events = fullscreen::Watch::new(popup.window);
        Some(Self {
            _events: events,
            popup,
        })
    }

    pub(super) fn update(&mut self, layout: &Layout, data: Readout) {
        let window = self.popup.window;
        let mut state = self.popup.state.borrow_mut();
        let content = layout.content();
        state.layout.trigger = layout.trigger;
        let content_changed = state.layout.content() != content;
        let needs_placement =
            content_changed || state.layout.position != layout.position || state.data.is_none();
        let changed = content_changed || state.data.as_ref() != Some(&data);
        if changed {
            if state
                .data
                .as_ref()
                .is_none_or(|old| old.scope != data.scope)
            {
                label_window(window, TITLE, data.scope);
            }
            let label = data.text(content);
            let redrawn = state
                .data
                .as_ref()
                .is_none_or(|old| old.parts != data.parts);
            state.size_pending |= content.grows() && (state.label != label || redrawn);
            state.data = Some(data);
            state.label = label;
            invalidate(window);
        }
        if needs_placement {
            state.restore(window, layout);
        } else {
            state.settle(window);
        }
        if changed
            && state.benchmark
            && let Some(data) = &state.data
        {
            emit_benchmark(BenchmarkEvent::BubbleReadout {
                show_tokens: content.shows_tokens(),
                show_cost: content.shows_cost(),
                period: data.period,
                tokens: data.tokens,
                cost: data.cost_text(),
                label: state.label.clone(),
            });
        }
    }

    pub(super) fn keep_above_taskbar(&mut self, enabled: bool) {
        let mut state = self.popup.state.borrow_mut();
        if state.keep_above_taskbar != enabled {
            state.keep_above_taskbar = enabled;
            if enabled {
                taskbar::nudge(self.popup.window);
            } else {
                kill_timer(self.popup.window, taskbar::TIMER);
            }
        }
    }

    /// Takes the size that has to wait while the pointer holds the bubble.
    pub(super) fn settle(&mut self) {
        self.popup.state.borrow_mut().settle(self.popup.window);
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
        self.let_go(window);
        self.reflow(window);
    }

    fn reflow(&mut self, window: HWND) {
        let saved = self.layout.position.as_ref();
        let target_id = saved.map(|position| position.display.as_str());
        let Some(display) = select_display(&self.displays, target_id) else {
            self.target = None;
            self.bounds = None;
            hide(window);
            return;
        };
        // The window can still be on another display, so its own DPI doesn't count.
        self.dpi = display.dpi;
        let content = self.layout.content();
        let width = match (content, &self.data) {
            (Content::Drawn, Some(data)) => {
                drawing(data, self.dpi).map(|picture| picture.width + px(DRAWING_PADDING, self.dpi))
            }
            _ if content.shows_cost() => measured_cost_width(&self.label, self.dpi),
            _ => None,
        };
        self.width = width.map(|width| (self.dpi, width));
        self.size_pending = false;
        let position = saved.filter(|position| display.matches(&position.display));
        let bounds = placement(
            Position::area(position, display.work, display.bounds),
            self.dpi,
            content,
            self.width_at_dpi(),
            position,
        );
        let target = self
            .displays
            .iter()
            .position(|item| std::ptr::eq(item, display))
            .unwrap();
        self.place(window, target, bounds);
        self.record_placement();
    }

    fn settle(&mut self, window: HWND) {
        if self.needs_resize() && self.press.is_none() {
            self.reflow(window);
        }
    }

    fn width_at_dpi(&self) -> Option<i32> {
        self.width.map(|(dpi, width)| {
            let dpi = u64::from(dpi);
            (width as u64 * u64::from(self.dpi)).div_ceil(dpi) as i32
        })
    }

    fn needs_resize(&self) -> bool {
        self.layout.content().grows()
            && (self.size_pending || self.width.is_some_and(|(dpi, _)| dpi != self.dpi))
    }

    fn place(&mut self, window: HWND, target: usize, bounds: Rect) {
        let target_changed = self.target != Some(target);
        self.target = Some(target);
        let resized = self
            .bounds
            .is_none_or(|old| old.width != bounds.width || old.height != bounds.height);
        if self.bounds != Some(bounds) || target_changed {
            if !place(window, bounds) {
                self.target = None;
                self.bounds = None;
                hide(window);
                return;
            }
            self.bounds = Some(bounds);
            if resized {
                let diameter = px(
                    if self.layout.content() != Content::Icon {
                        13
                    } else {
                        ICON_SIZE
                    },
                    self.dpi,
                )
                .min(bounds.width.min(bounds.height));
                round(window, bounds.width, bounds.height, diameter);
                invalidate(window);
            }
        }
        if target_changed {
            self.sync_visibility(window, true);
        }
    }

    fn sync_visibility(&mut self, window: HWND, new_display: bool) {
        let previous = self.fullscreen;
        let display = self.target.and_then(|target| self.displays.get(target));
        self.fullscreen = fullscreen::tracked_window(window, display, previous, new_display);
        let suppressed = !is_none(self.fullscreen);
        let visible = self.bounds.is_some() && !suppressed;
        let changed = fullscreen::show(window, visible);
        if self.keep_above_taskbar && visible && changed.is_some() {
            taskbar::nudge(window);
        }
        if self.benchmark
            && let Some(focus_preserved) = changed
        {
            emit_benchmark(BenchmarkEvent::BubbleVisibility {
                visible,
                fullscreen: suppressed,
                focus_preserved,
            });
        }
        if suppressed && is_none(previous) && self.press.is_some() {
            self.let_go(window);
            self.reflow(window);
        }
    }

    /// Starts one preview delay each time the pointer enters the bubble.
    fn hover(&mut self, window: HWND) {
        if self.hovered || self.press.is_some() || self.layout.trigger != Trigger::Hover {
            return;
        }
        self.hovered = follow_pointer(window);
        if self.hovered {
            set_timer(window, HOVER_TIMER, HOVER_DELAY_MS);
        }
    }

    fn preview(&self) {
        if let Some(bounds) = self.bounds
            && self.press.is_none()
            && self.layout.trigger == Trigger::Hover
            && cursor().is_some_and(|at| bounds.contains(at.x, at.y))
        {
            (self.action)(Event::Preview(bounds));
        }
    }

    fn down(&mut self, window: HWND) {
        kill_timer(window, HOVER_TIMER);
        if let (Some(at), Some(bounds)) = (cursor(), self.bounds) {
            self.press = Some(Press {
                start: at,
                offset: POINT {
                    x: at.x - bounds.x,
                    y: at.y - bounds.y,
                },
                moving: false,
            });
            capture_pointer(window);
            // A window in the background only surely has the pointer while that is over it.
            set_timer(window, DRAG_TIMER, 16);
        }
    }

    fn motion(&mut self, window: HWND) {
        let (Some(at), Some(mut press)) = (cursor(), self.press) else {
            return;
        };
        if !press.moving {
            let (threshold_x, threshold_y) = drag_distance(self.dpi);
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
            // Behind the taskbar it would be out of reach.
            let area = if self.keep_above_taskbar {
                self.displays[target].bounds
            } else {
                self.displays[target].work
            };
            self.dpi = self.displays[target].dpi;
            let (width, height) =
                dimensions(area, self.dpi, self.layout.content(), self.width_at_dpi());
            let bounds = Rect {
                x: (at.x - press.offset.x.min(width - 1))
                    .clamp(area.x, area.x + area.width - width),
                y: (at.y - press.offset.y.min(height - 1))
                    .clamp(area.y, area.y + area.height - height),
                width,
                height,
            };
            self.place(window, target, bounds);
        }
    }

    fn let_go(&mut self, window: HWND) {
        self.press = None;
        kill_timer(window, DRAG_TIMER);
        release_pointer(window);
    }

    fn up(&mut self, window: HWND) {
        self.motion(window);
        let Some(press) = self.press else { return };
        self.let_go(window);
        let (Some(bounds), Some(target)) = (self.bounds, self.target) else {
            return;
        };
        if press.moving {
            let display = &self.displays[target];
            let position = Position::from_bounds(
                display.preferred_id().to_owned(),
                display.bounds,
                bounds,
                true,
            );
            self.layout.position = Some(position.clone());
            self.record_placement();
            (self.action)(Event::Move(position));
        } else if cursor().is_some_and(|at| bounds.contains(at.x, at.y)) {
            if self.benchmark {
                emit_benchmark(BenchmarkEvent::BubbleOpened);
            }
            (self.action)(Event::Open);
        }
        if self.needs_resize() {
            self.reflow(window);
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
                display_area: display.bounds.values(),
                placement_area: Position::area(
                    self.layout
                        .position
                        .as_ref()
                        .filter(|position| display.matches(&position.display)),
                    display.work,
                    display.bounds,
                )
                .values(),
                displays: self.displays.len(),
                primary: display.primary,
                dpi: self.dpi,
            });
        }
    }
}

fn measured_cost_width(label: &str, dpi: u32) -> Option<i32> {
    Font::new(px(13, dpi), 600)
        .measure_width(label)
        .map(|width| width + px(20, dpi) + px(6, dpi) + px(2, dpi))
}

impl Handler for State {
    fn handle(&mut self, window: HWND, message: Message) -> bool {
        match message {
            Message::LayoutChanged => {
                // The pointer stays anchored when a drag crosses a DPI boundary.
                self.displays = displays();
                self.target = None;
                if self.press.is_some_and(|press| press.moving) {
                    self.motion(window);
                } else {
                    self.reflow(window);
                }
            }
            Message::VisibilityChanged => {
                self.sync_visibility(window, false);
                if self.keep_above_taskbar {
                    taskbar::nudge(window);
                }
            }
            Message::Timer(taskbar::TIMER) => taskbar::settled(window),
            Message::Timer(DRAG_TIMER) if button_held() => self.motion(window),
            Message::Timer(DRAG_TIMER) | Message::Released => self.up(window),
            Message::Timer(HOVER_TIMER) => {
                kill_timer(window, HOVER_TIMER);
                self.preview();
            }
            Message::Pressed => self.down(window),
            Message::Moved { .. } => {
                self.hover(window);
                self.motion(window);
            }
            Message::Left => {
                self.hovered = false;
                kill_timer(window, HOVER_TIMER);
            }
            Message::Cancelled => {
                self.let_go(window);
                self.reflow(window);
            }
            Message::PointerLost if self.press.is_some() => {
                self.let_go(window);
                self.reflow(window);
            }
            Message::Paint => paint(window, |dc| {
                if let (Some(bounds), Some(data)) = (self.bounds, &self.data) {
                    draw(
                        dc,
                        bounds.width,
                        bounds.height,
                        self.dpi,
                        self.layout.content(),
                        &self.label,
                        data,
                    );
                }
            }),
            _ => return false,
        }
        true
    }
}

fn drawing(data: &Readout, dpi: u32) -> Option<composition::Picture> {
    drawing_of(data, px(DRAWING_HEIGHT, dpi))
}

fn drawing_of(data: &Readout, height: i32) -> Option<composition::Picture> {
    let look = composition::Look::on_bubble(data.palette);
    composition::picture(&data.parts, height, look)
}

/// The drawing, smaller when the display has no room for all of it.
fn fitted(data: &Readout, dpi: u32, width: i32) -> Option<composition::Picture> {
    let picture = drawing(data, dpi)?;
    let room = width - px(DRAWING_PADDING, dpi);
    if picture.width <= room {
        return Some(picture);
    }
    let height = i64::from(px(DRAWING_HEIGHT, dpi)) * i64::from(room);
    drawing_of(data, (height / i64::from(picture.width)).max(1) as i32)
}

fn draw(dc: HDC, width: i32, height: i32, dpi: u32, content: Content, label: &str, data: &Readout) {
    let palette = data.palette;
    let scale = |size| px(size, dpi);
    let bounds = Rect {
        x: 0,
        y: 0,
        width,
        height,
    };
    fill(dc, rect(bounds), palette.card);
    if let Some(picture) = fitted(data, dpi, width) {
        let x = ((width - picture.width) / 2).max(0);
        picture.paint(dc, x, (height - picture.height) / 2, palette.card);
        return;
    }
    if matches!(content, Content::Icon | Content::Drawn) {
        text(
            dc,
            &Font::new(scale(13), 700),
            rect(bounds),
            "Σ",
            palette.text,
            true,
        );
        return;
    }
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
    if width > scale(28) {
        text(
            dc,
            &Font::new(scale(13), 600),
            RECT {
                left: scale(20),
                right: width - scale(6),
                top: 0,
                bottom: height,
            },
            label,
            palette.accent,
            true,
        );
    }
}

// These need the messages and pictures of Windows.
#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn cost_capsule_leaves_room_for_the_measured_label_at_each_scale() {
        let label = "$1234567.89 USD (partial)";
        let work = Rect {
            x: -900,
            y: 0,
            width: 900,
            height: 600,
        };
        for dpi in [96, 120, 144] {
            let text_width = Font::new(px(13, dpi), 600).measure_width(label).unwrap();
            let measured = measured_cost_width(label, dpi);
            let bounds = placement(work, dpi, Content::Cost, measured, None);
            assert!(bounds.width > px(78, dpi));
            assert!(bounds.width - px(20, dpi) - px(6, dpi) >= text_width);
            assert_eq!(bounds.x + bounds.width, work.x + work.width);
        }
    }

    #[test]
    fn the_bubble_takes_the_scale_of_the_display_it_moves_to() {
        use crate::windows::surface::tests::{keep_off_screen, two_displays};
        let mut bubble = Window::new(false, |_| {}).unwrap();
        keep_off_screen(bubble.popup.window);
        bubble.popup.state.borrow_mut().displays = two_displays();
        for (index, dpi) in [(1, 192), (0, 96)] {
            let work = two_displays()[index].work;
            let at = Rect {
                x: work.x + 40,
                y: work.y + 40,
                width: 48,
                height: 48,
            };
            let name = format!("DISPLAY{}", index + 1);
            let layout = Layout {
                position: Some(Position::from_bounds(name, work, at, false)),
                ..Layout::default()
            };
            bubble.restore(&layout);
            let state = bubble.popup.state.borrow();
            let width = dimensions(work, dpi, layout.content(), None).0;
            assert_eq!(
                (state.dpi, state.bounds.map(|at| at.width)),
                (dpi, Some(width))
            );
        }
    }

    #[test]
    fn drawings_fit_the_bubble_at_every_scale() {
        use crate::windows::{
            appearance::Palette,
            composition::{Drawn, tests::every_style, tests::resolved},
            surface::tests::picture,
        };

        let work = Rect {
            x: 0,
            y: 0,
            width: 7680,
            height: 4000,
        };
        let every = every_style();
        let mut shown: Vec<_> = Drawn::PRESETS.iter().map(|(drawn, _)| *drawn).collect();
        shown.push(Drawn::Custom);
        for dpi in [96, 120, 144, 192, 240, 288] {
            for (index, drawn) in shown.iter().enumerate() {
                let data = Readout {
                    scope: None,
                    palette: Palette::for_dark(index % 2 == 0),
                    period: None,
                    tokens: None,
                    compact: Default::default(),
                    cost: None,
                    parts: resolved(*drawn, &every[..12], false, true, None).parts,
                };
                let content = drawing(&data, dpi).unwrap();
                assert_eq!(content.height, px(24, dpi));
                let width = content.width + px(DRAWING_PADDING, dpi);
                let (width, height) = dimensions(work, dpi, Content::Drawn, Some(width));
                assert_eq!(height, px(ICON_SIZE, dpi));
                assert!(width >= content.width + px(DRAWING_PADDING, dpi));
                let pixels = picture(&format!("bubble-{index}-{dpi}"), (width, height), |dc| {
                    draw(dc, width, height, dpi, Content::Drawn, "", &data);
                });
                let card = pixels[0];
                assert!(pixels.iter().any(|pixel| *pixel != card));
                // Nothing touches the edge the window region cuts.
                let edge = pixels.iter().take(width as usize);
                assert!(
                    edge.chain(pixels.iter().rev().take(width as usize))
                        .all(|pixel| *pixel == card)
                );
            }
        }
    }
}
