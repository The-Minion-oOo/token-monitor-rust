//! The small windows of the dock and the bubble as panels, which take the pointer without the
//! focus. Everything here runs on the main thread, where eframe calls the app too.
//!
//! macOS counts in points from the bottom of the first display. The app counts in pixels from its
//! top, with the scale of the sharpest display for all of them.

use super::canvas::{Canvas, HDC};
use super::shared::{Display, Message, Rect, WHEEL_STEP};
use crate::windows::native::{HWND, NO_WINDOW, POINT, handle_of};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSApplicationDidChangeScreenParametersNotification,
    NSApplicationPresentationOptions, NSBackingStoreType, NSColor, NSEvent, NSEventMask, NSPanel,
    NSScreen, NSStatusWindowLevel, NSTrackingArea, NSTrackingAreaOptions, NSView,
    NSWindowCollectionBehavior, NSWindowStyleMask, NSWorkspace,
    NSWorkspaceActiveSpaceDidChangeNotification, NSWorkspaceDidActivateApplicationNotification,
};
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGImage, CGImageAlphaInfo,
    CGImageByteOrderInfo,
};
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSNumber, NSPoint, NSRect, NSRunLoop,
    NSRunLoopCommonModes, NSSize, NSString, NSTimer, ns_string,
};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ptr::NonNull;
use std::rc::Rc;

/// A window that draws itself and takes the pointer without the focus.
pub(in crate::windows) trait Handler: 'static {
    /// Returns whether it did something.
    fn handle(&mut self, window: HWND, message: Message) -> bool;
}

pub(in crate::windows) struct Popup<S> {
    pub window: HWND,
    pub state: Rc<RefCell<S>>,
}

type Tell = Rc<dyn Fn(Message)>;

struct Shown {
    panel: Retained<NSPanel>,
    view: Retained<SurfaceView>,
    tell: Tell,
    at: Rect,
    /// The diameter of round corners, for a window that knows no transparency itself.
    round: i32,
    /// Which pixels can be seen, row by row. The others leave their clicks to the window below.
    seen: Vec<bool>,
    /// Whether a paint is on its way.
    painting: bool,
}

struct Timer {
    window: HWND,
    number: usize,
    every: u32,
    timer: Retained<NSTimer>,
}

impl Drop for Timer {
    fn drop(&mut self) {
        self.timer.invalidate();
    }
}

#[derive(Default)]
struct Host {
    windows: BTreeMap<HWND, Shown>,
    timers: Vec<Timer>,
    /// What tells about the pointer over other windows, the displays and the space in front.
    monitors: Vec<Retained<AnyObject>>,
    watches: Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
}

thread_local! {
    static HOST: RefCell<Host> = RefCell::default();
}

fn with<R>(window: HWND, look: impl FnOnce(&mut Shown) -> R) -> Option<R> {
    HOST.with_borrow_mut(|host| host.windows.get_mut(&window).map(look))
}

/// The panel of a window. AppKit can call back while it changes one, so nothing is borrowed then.
fn panel_of(window: HWND) -> Option<Retained<NSPanel>> {
    with(window, |shown| shown.panel.clone())
}

fn put(panel: &NSPanel, at: Rect) {
    panel.setFrame_display(to_points(at), true);
}

fn tell(window: HWND, message: Message) {
    if let Some(tell) = with(window, |shown| shown.tell.clone()) {
        tell(message);
    }
}

fn tell_all(message: Message) {
    let windows: Vec<_> = HOST.with_borrow(|host| host.windows.keys().copied().collect());
    for window in windows {
        tell(window, message);
    }
}

struct Pointer {
    window: Cell<HWND>,
    /// What is left of a step of the wheel. A trackpad sends many small parts.
    wheel: Cell<f64>,
}

define_class!(
    // SAFETY: NSView has no subclassing requirements, and the class has no Drop.
    #[unsafe(super = NSView)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Pointer]
    struct SurfaceView;

    unsafe impl NSObjectProtocol for SurfaceView {}

    impl SurfaceView {
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.tell(Message::Moved { held: button_held() });
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, _event: &NSEvent) {
            self.tell(Message::Moved { held: false });
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, _event: &NSEvent) {
            self.tell(Message::Moved { held: true });
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.tell(Message::Left);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            self.tell(Message::Pressed);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {
            self.tell(Message::Released);
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            // A wheel counts lines, and a trackpad points, of which about ten make a line.
            let line = if event.hasPreciseScrollingDeltas() { 10.0 } else { 1.0 };
            let wheel = &self.ivars().wheel;
            let turned = wheel.get() + event.scrollingDeltaY() / line * f64::from(WHEEL_STEP);
            let whole = (turned / f64::from(WHEEL_STEP)).trunc() * f64::from(WHEEL_STEP);
            wheel.set(turned - whole);
            if whole != 0.0 {
                self.tell(Message::Wheel(whole as i16));
            }
        }
    }
);

impl SurfaceView {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Pointer {
            window: Cell::new(NO_WINDOW),
            wheel: Cell::new(0.0),
        });
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
        // NSView initializes the superclass while the Rust ivars stay attached.
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        view.setWantsLayer(true);
        let options = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::ActiveAlways
            | NSTrackingAreaOptions::InVisibleRect;
        // The view owns the tracking area and gets its events.
        let tracking = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                frame,
                options,
                Some(&view),
                None,
            )
        };
        view.addTrackingArea(&tracking);
        view
    }

    fn tell(&self, message: Message) {
        tell(self.ivars().window.get(), message);
    }
}

/// The sharpest display's pixels in a point.
fn scale() -> f64 {
    let Some(mtm) = MainThreadMarker::new() else {
        return 1.0;
    };
    let screens = NSScreen::screens(mtm).to_vec();
    let scales = screens.iter().map(|screen| screen.backingScaleFactor());
    scales.fold(1.0, f64::max)
}

/// How high the first display is, which both ways of counting start from.
fn height() -> f64 {
    let screens = MainThreadMarker::new().map(NSScreen::screens);
    let first = screens.and_then(|screens| screens.firstObject());
    first.map_or(0.0, |screen| screen.frame().size.height)
}

pub(in crate::windows) fn from_points(frame: NSRect) -> Rect {
    let scale = scale();
    let whole = |points: f64| (points * scale).round() as i32;
    let top = height() - frame.origin.y - frame.size.height;
    Rect {
        x: whole(frame.origin.x),
        y: whole(top),
        width: whole(frame.size.width),
        height: whole(frame.size.height),
    }
}

pub(in crate::windows) fn to_points(at: Rect) -> NSRect {
    let scale = scale();
    let [x, y, width, tall] = at.values().map(|pixels| f64::from(pixels) / scale);
    let bottom = height() - y - tall;
    NSRect::new(NSPoint::new(x, bottom), NSSize::new(width, tall))
}

/// A panel above the other windows, on every space and beside full-screen apps.
pub(in crate::windows) fn panel(mtm: MainThreadMarker) -> Retained<NSPanel> {
    let first = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        first,
        NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    // The app keeps the panel, so closing it must not free it.
    unsafe { panel.setReleasedWhenClosed(false) };
    panel.setFloatingPanel(true);
    panel.setBecomesKeyOnlyIfNeeded(true);
    panel.setMovable(false);
    panel.setHidesOnDeactivate(false);
    panel.setOpaque(false);
    panel.setHasShadow(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setLevel(NSStatusWindowLevel);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    panel
}

/// A picture whose colours are already multiplied by the alpha in the fourth byte.
pub(in crate::windows) fn image(
    pixels: &mut [[u8; 4]],
    width: i32,
    height: i32,
) -> Option<CFRetained<CGImage>> {
    let (wide, high) = (usize::try_from(width).ok()?, usize::try_from(height).ok()?);
    if pixels.len() != wide * high || pixels.is_empty() {
        return None;
    }
    let space = CGColorSpace::new_device_rgb()?;
    let kind = CGImageByteOrderInfo::Order32Little.0 | CGImageAlphaInfo::PremultipliedFirst.0;
    // The image is a copy, so the pixels only have to live until then.
    let context = unsafe {
        let start = pixels.as_mut_ptr().cast();
        CGBitmapContextCreate(start, wide, high, 8, wide * 4, Some(&space), kind)
    }?;
    CGBitmapContextCreateImage(Some(&context))
}

impl<S: Handler> Popup<S> {
    /// Every window here has transparency and can be found by its title.
    pub fn surface(
        _class: &'static str,
        title: &str,
        _layered: bool,
        _capture: bool,
        state: S,
    ) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let panel = panel(mtm);
        panel.setTitle(&NSString::from_str(title));
        let view = SurfaceView::new(mtm);
        panel.setContentView(Some(&view));
        let window = handle_of(&panel);
        view.ivars().window.set(window);
        let state = Rc::new(RefCell::new(state));
        let weak = Rc::downgrade(&state);
        // One message can cause another, which then waits for its turn.
        let waiting = RefCell::new(VecDeque::new());
        let tell = move |message| {
            waiting.borrow_mut().push_back(message);
            let Some(state) = weak.upgrade() else { return };
            while let Ok(mut state) = state.try_borrow_mut() {
                let Some(next) = waiting.borrow_mut().pop_front() else {
                    break;
                };
                state.handle(window, next);
            }
        };
        let shown = Shown {
            panel,
            view,
            tell: Rc::new(tell),
            at: Rect::default(),
            round: 0,
            seen: Vec::new(),
            painting: false,
        };
        HOST.with_borrow_mut(|host| host.windows.insert(window, shown));
        listen();
        Some(Self { window, state })
    }
}

impl<S> Drop for Popup<S> {
    fn drop(&mut self) {
        let window = self.window;
        let gone = HOST.try_with(|host| {
            let mut host = host.borrow_mut();
            let shown = host.windows.remove(&window);
            let (over, kept) = std::mem::take(&mut host.timers)
                .into_iter()
                .partition::<Vec<_>, _>(|timer| timer.window == window);
            host.timers = kept;
            let last = host.windows.is_empty();
            let monitors = last.then(|| std::mem::take(&mut host.monitors));
            let watches = last.then(|| std::mem::take(&mut host.watches));
            (shown, over, monitors, watches)
        });
        // AppKit can call back while these go, so nothing is borrowed now.
        if let Ok((shown, _timers, monitors, watches)) = gone {
            if let Some(shown) = shown {
                shown.panel.orderOut(None);
                shown.panel.close();
            }
            for monitor in monitors.into_iter().flatten() {
                unsafe { NSEvent::removeMonitor(&monitor) };
            }
            for watch in watches.into_iter().flatten() {
                for center in centers() {
                    unsafe { center.removeObserver(watch.as_ref()) };
                }
            }
        }
    }
}

fn centers() -> [Retained<NSNotificationCenter>; 2] {
    [
        NSNotificationCenter::defaultCenter(),
        NSWorkspace::sharedWorkspace().notificationCenter(),
    ]
}

/// Starts to hear about the pointer, the displays and the app in front.
fn listen() {
    if HOST.with_borrow(|host| !host.monitors.is_empty()) {
        return;
    }
    let mask = NSEventMask::MouseMoved | NSEventMask::LeftMouseDragged;
    let elsewhere = RcBlock::new(|_event: NonNull<NSEvent>| follow());
    let here = RcBlock::new(|event: NonNull<NSEvent>| {
        follow();
        event.as_ptr()
    });
    let monitors = [
        NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &elsewhere),
        // The event goes on unchanged.
        unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &here) },
    ];
    let layout = RcBlock::new(|_: NonNull<NSNotification>| tell_all(Message::LayoutChanged));
    let front = RcBlock::new(|_: NonNull<NSNotification>| tell_all(Message::VisibilityChanged));
    let [own, workspace] = centers();
    // Without a queue the blocks run where the note is sent, on the main thread.
    let watches = unsafe {
        let note = NSApplicationDidChangeScreenParametersNotification;
        let layout =
            own.addObserverForName_object_queue_usingBlock(Some(note), None, None, &layout);
        let notes = [
            NSWorkspaceActiveSpaceDidChangeNotification,
            NSWorkspaceDidActivateApplicationNotification,
        ];
        let [space, app] = notes.map(|note| {
            workspace.addObserverForName_object_queue_usingBlock(Some(note), None, None, &front)
        });
        vec![layout, space, app]
    };
    HOST.with_borrow_mut(|host| {
        host.monitors = monitors.into_iter().flatten().collect();
        host.watches = watches;
    });
}

/// Lets clicks through wherever a window shows nothing. macOS gives every click in the rectangle
/// of a window to that window.
fn follow() {
    let Some(at) = pointer() else { return };
    // A drag stays with the window where it began.
    if button_held() {
        return;
    }
    let known: Vec<_> = HOST.with_borrow(|host| {
        let windows = host.windows.values();
        windows
            .map(|shown| (shown.panel.clone(), !shown.can_be_seen(at)))
            .collect()
    });
    for (panel, through) in known {
        if panel.ignoresMouseEvents() != through {
            panel.setIgnoresMouseEvents(through);
        }
    }
}

impl Shown {
    fn can_be_seen(&self, at: POINT) -> bool {
        let inside = self.at.contains(at.x, at.y);
        let index =
            (at.y - self.at.y) as i64 * i64::from(self.at.width) + (at.x - self.at.x) as i64;
        let seen = |index: usize| self.seen.get(index).is_none_or(|seen| *seen);
        inside && usize::try_from(index).is_ok_and(seen)
    }
}

impl Canvas {
    /// Shows the picture as the whole window. Its colours are already multiplied by the alpha in
    /// the fourth byte.
    pub fn show(mut self, window: HWND, at: Rect) -> bool {
        let (width, height) = (self.width, self.height);
        let pixels = self.pixels_mut();
        let seen = pixels.iter().map(|pixel| pixel[3] > 0).collect();
        let Some(image) = image(pixels, width, height) else {
            return false;
        };
        let known = with(window, |shown| {
            let moved = std::mem::replace(&mut shown.at, at) != at;
            shown.seen = seen;
            (shown.panel.clone(), shown.view.layer(), moved)
        });
        let Some((panel, Some(layer), moved)) = known else {
            return false;
        };
        if moved {
            put(&panel, at);
        }
        // A layer takes an image of Core Graphics as its contents.
        unsafe { layer.setContents(Some(image.as_ref())) };
        follow();
        true
    }
}

pub(in crate::windows) fn paint(window: HWND, draw: impl FnOnce(HDC)) {
    let Some((at, round)) = with(window, |shown| (shown.at, shown.round)) else {
        return;
    };
    let Some(mut canvas) = Canvas::new(at.width, at.height) else {
        return;
    };
    draw(canvas.dc());
    canvas.round_off(round);
    canvas.show(window, at);
}

fn after(milliseconds: u32, repeats: bool, run: impl Fn() + 'static) -> Retained<NSTimer> {
    let block = RcBlock::new(move |_: NonNull<NSTimer>| run());
    let seconds = f64::from(milliseconds) / 1000.0;
    // The timer belongs to the run loop of this thread, also while a menu or a drag runs it.
    unsafe {
        let timer = NSTimer::timerWithTimeInterval_repeats_block(seconds, repeats, &block);
        NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        timer
    }
}

pub(in crate::windows) fn invalidate(window: HWND) {
    let first = with(window, |shown| {
        !std::mem::replace(&mut shown.painting, true)
    });
    if first == Some(true) {
        after(0, false, move || {
            with(window, |shown| shown.painting = false);
            tell(window, Message::Paint);
        });
    }
}

/// Updates the name of this window.
pub(in crate::windows) fn label_window(window: HWND, title: &str, scope: Option<&str>) {
    let title = scope.map_or_else(|| title.to_owned(), |scope| format!("{title} · {scope}"));
    if let Some(panel) = panel_of(window) {
        panel.setTitle(&NSString::from_str(&title));
    }
}

pub(in crate::windows) fn set_timer(window: HWND, number: usize, milliseconds: u32) {
    let every = milliseconds.max(1);
    let timer = after(every, true, move || tell(window, Message::Timer(number)));
    // A tenth lets macOS wake up once for several timers.
    timer.setTolerance(f64::from(every) / 10_000.0);
    let next = Timer {
        window,
        number,
        every,
        timer,
    };
    HOST.with_borrow_mut(|host| {
        host.timers
            .retain(|known| (known.window, known.number) != (window, number));
        host.timers.push(next);
    });
}

pub(in crate::windows) fn kill_timer(window: HWND, number: usize) {
    HOST.with_borrow_mut(|host| {
        host.timers
            .retain(|known| (known.window, known.number) != (window, number));
    });
}

/// Has a window look for the pointer again and again, `every` so many milliseconds, with this
/// `timer`. `None` ends it.
pub(in crate::windows) fn check_pointer(window: HWND, timer: usize, every: Option<u32>) {
    let same = every.is_some_and(|every| {
        HOST.with_borrow(|host| {
            let mut timers = host.timers.iter();
            timers.any(|known| (known.window, known.number, known.every) == (window, timer, every))
        })
    });
    match every {
        Some(_) if same => (),
        Some(every) => set_timer(window, timer, every),
        None => kill_timer(window, timer),
    }
}

/// The window that has the focus, to see that showing another one doesn't take it.
pub(in crate::windows) fn focus() -> HWND {
    let app = MainThreadMarker::new().map(NSApplication::sharedApplication);
    let key = app.and_then(|app| app.keyWindow());
    key.map_or(NO_WINDOW, |window| handle_of(&window))
}

/// Puts the window above the others without the focus. A hidden one stays hidden, and is above them
/// once it shows.
pub(in crate::windows) fn raise(window: HWND) -> bool {
    let Some(panel) = panel_of(window) else {
        return false;
    };
    if panel.isVisible() {
        panel.orderFrontRegardless();
    }
    true
}

/// Moves and sizes the window above the others without the focus.
pub(in crate::windows) fn place(window: HWND, at: Rect) -> bool {
    with(window, |shown| shown.at = at);
    let panel = panel_of(window);
    panel.inspect(|panel| put(panel, at)).is_some()
}

/// Has [`paint`] round the corners off.
pub(in crate::windows) fn round(window: HWND, _width: i32, _height: i32, diameter: i32) {
    with(window, |shown| shown.round = diameter);
}

pub(in crate::windows) fn hide(window: HWND) {
    fullscreen::show(window, false);
}

pub(in crate::windows) fn is_shown(window: HWND) -> bool {
    panel_of(window).is_some_and(|panel| panel.isVisible())
}

/// macOS keeps the pointer for a view by itself while a button is held.
pub(in crate::windows) fn capture_pointer(_window: HWND) {}

pub(in crate::windows) fn release_pointer(_window: HWND) {}

/// The view always hears when the pointer leaves.
pub(in crate::windows) fn follow_pointer(_window: HWND) -> bool {
    true
}

pub(in crate::windows) fn pointer() -> Option<POINT> {
    let at = NSEvent::mouseLocation();
    let at = from_points(NSRect::new(at, NSSize::new(0.0, 0.0)));
    Some(POINT { x: at.x, y: at.y })
}

/// Whether the main button of the mouse is down, also over other windows.
pub(in crate::windows) fn button_held() -> bool {
    NSEvent::pressedMouseButtons() & 1 != 0
}

/// How far the pointer moves before a press becomes a drag.
pub(in crate::windows) fn drag_distance(dpi: u32) -> (i32, i32) {
    let distance = super::shared::px(4, dpi).max(3);
    (distance, distance)
}

pub(in crate::windows) fn is_none(window: HWND) -> bool {
    window == NO_WINDOW
}

/// The displays with the room that the menu bar and the Dock leave.
pub(in crate::windows) fn displays() -> Vec<Display> {
    let Some(mtm) = MainThreadMarker::new() else {
        return Vec::new();
    };
    let dpi = (scale() * 96.0).round() as u32;
    let screens = NSScreen::screens(mtm).to_vec();
    let mut list: Vec<_> = screens
        .iter()
        .enumerate()
        .map(|(index, screen)| {
            let number = screen
                .deviceDescription()
                .objectForKey(ns_string!("NSScreenNumber"))
                .and_then(|value| value.downcast::<NSNumber>().ok());
            Display {
                ids: number
                    .map(|number| format!("display-{}", number.unsignedIntValue()))
                    .into_iter()
                    .collect::<BTreeSet<_>>(),
                name: screen.localizedName().to_string(),
                // The first one has the menu bar.
                primary: index == 0,
                work: from_points(screen.visibleFrame()),
                bounds: from_points(screen.frame()),
                dpi,
            }
        })
        .collect();
    list.sort_unstable_by_key(|display| (!display.primary, display.work.x, display.work.y));
    list
}

/// Windows of other apps that fill a display.
pub(in crate::windows) mod fullscreen {
    use super::*;

    /// The host follows the space in front for every window of the app.
    pub(in crate::windows) struct Watch;

    impl Watch {
        pub fn new(_window: HWND) -> Self {
            Self
        }
    }

    /// macOS only says whether the app in front fills its display, and not which window does.
    pub(in crate::windows) fn tracked_window(
        _window: HWND,
        display: Option<&Display>,
        _previous: HWND,
        _new_display: bool,
    ) -> HWND {
        let Some(mtm) = MainThreadMarker::new() else {
            return NO_WINDOW;
        };
        let app = NSApplication::sharedApplication(mtm);
        let full = NSApplicationPresentationOptions::FullScreen;
        let filled = app.currentSystemPresentationOptions().contains(full);
        // The display with the window in front is the main one.
        let front = NSScreen::mainScreen(mtm).map(|screen| from_points(screen.frame()));
        let here = display.is_some_and(|display| Some(display.bounds) == front);
        if filled && here { 1 } else { NO_WINDOW }
    }

    /// Returns whether the focus stayed where it was, or nothing if there was no change.
    pub(in crate::windows) fn show(window: HWND, visible: bool) -> Option<bool> {
        let before = focus();
        let (panel, at) = with(window, |shown| (shown.panel.clone(), shown.at))?;
        if panel.isVisible() == visible {
            return None;
        }
        if visible {
            put(&panel, at);
            panel.orderFrontRegardless();
        } else {
            panel.orderOut(None);
        }
        Some(before == focus())
    }
}

#[path = "../unix/no_events.rs"]
mod no_events;
pub(in crate::windows) use no_events::{seen, taskbar};
