use crate::desktop_ui::format_tokens;
use crate::notch_geometry::{Layout, NotchMode, Pose, Rect, Screen, layout};
use crate::session_activity::{Activity, CodexActivity};
use chrono::Utc;
use eframe::egui::Context;
use objc2::rc::Retained;
use objc2::runtime::NSObjectProtocol;
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSEvent, NSFont, NSPanel, NSScreen, NSStatusWindowLevel,
    NSTextAlignment, NSTextField, NSTrackingArea, NSTrackingAreaOptions, NSView,
    NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use objc2_quartz_core::CACornerMask;
use serde::Serialize;
use std::cell::Cell;
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TrySendError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::platform::active_screen;

const POLL: Duration = Duration::from_secs(2);
const LEAVE_DELAY: Duration = Duration::from_millis(100);

struct Watcher {
    updates: Receiver<Activity>,
    stop: Sender<()>,
    task: Option<JoinHandle<()>>,
}

impl Watcher {
    fn start(home: PathBuf, ctx: Context) -> io::Result<Self> {
        let (stop, cancel) = mpsc::channel();
        let (send, updates) = mpsc::sync_channel(1);
        let task = thread::Builder::new()
            .name("session activity".into())
            .spawn(move || {
                let mut source = CodexActivity::new(&home);
                let mut previous = Activity::default();
                loop {
                    let activity = source.scan(Utc::now());
                    if activity != previous {
                        match send.try_send(activity) {
                            Ok(()) => {
                                previous = activity;
                                ctx.request_repaint();
                            }
                            Err(TrySendError::Full(_)) => {}
                            Err(TrySendError::Disconnected(_)) => return,
                        }
                    }
                    if cancel.recv_timeout(POLL) != Err(RecvTimeoutError::Timeout) {
                        return;
                    }
                }
            })?;
        Ok(Self {
            updates,
            stop,
            task: Some(task),
        })
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(task) = self.task.take()
            && task.is_finished()
        {
            let _ = task.join();
        }
    }
}

struct Pointer {
    hovering: Cell<bool>,
    clicked: Cell<bool>,
    ctx: Context,
}

impl Pointer {
    fn hover(&self, value: bool) {
        self.hovering.set(value);
        self.ctx.request_repaint();
    }

    fn click(&self) {
        self.clicked.set(true);
        self.ctx.request_repaint();
    }
}

define_class!(
    // NSView is subclassed for pointer callbacks on the AppKit thread.
    #[unsafe(super = NSView)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Pointer]
    struct NotchPointerView;

    unsafe impl NSObjectProtocol for NotchPointerView {}

    impl NotchPointerView {
        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.ivars().hover(true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.ivars().hover(false);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            self.ivars().click();
        }
    }
);

impl NotchPointerView {
    fn new(ctx: &Context, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Pointer {
            hovering: Cell::new(false),
            clicked: Cell::new(false),
            ctx: ctx.clone(),
        });
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
        // NSView initializes the superclass while the Rust ivars stay attached.
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        let options = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::ActiveAlways
            | NSTrackingAreaOptions::InVisibleRect;
        // The view owns the tracking area and receives the pointer callbacks.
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
}

struct Panel {
    window: Retained<NSPanel>,
    content: Retained<NSView>,
    pointer: Retained<NotchPointerView>,
    running: Retained<NSTextField>,
    waiting: Retained<NSTextField>,
    total: Retained<NSTextField>,
    rendered: Option<Rendered>,
}

#[derive(Clone, Copy, PartialEq)]
struct Rendered {
    layout: Layout,
    pose: Pose,
    activity: Activity,
    today: Option<u128>,
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}

fn bounds(native: NSRect) -> Rect {
    Rect {
        x: native.origin.x,
        y: native.origin.y,
        width: native.size.width,
        height: native.size.height,
    }
}

fn screen(native: &NSScreen) -> Screen {
    Screen {
        bounds: bounds(native.frame()),
        safe_top: native.safeAreaInsets().top,
        left: bounds(native.auxiliaryTopLeftArea()),
        right: bounds(native.auxiliaryTopRightArea()),
        scale: native.backingScaleFactor(),
    }
}

impl Panel {
    fn new(ctx: &Context) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let first = rect(0.0, 0.0, 1.0, 1.0);
        let window = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            first,
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setFloatingPanel(true);
        window.setBecomesKeyOnlyIfNeeded(true);
        window.setMovable(false);
        window.setHidesOnDeactivate(false);
        window.setOpaque(false);
        window.setBackgroundColor(Some(&NSColor::clearColor()));
        window.setLevel(NSStatusWindowLevel);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        let content = NSView::initWithFrame(NSView::alloc(mtm), first);
        content.setWantsLayer(true);
        let label = || {
            let label = NSTextField::labelWithString(&NSString::from_str(""), mtm);
            label.setAlignment(NSTextAlignment::Center);
            label.setTextColor(Some(&NSColor::whiteColor()));
            label.setFont(Some(&NSFont::systemFontOfSize(13.0)));
            content.addSubview(&label);
            label
        };
        let running = label();
        let waiting = label();
        let total = label();
        let pointer = NotchPointerView::new(ctx, mtm);
        content.addSubview(&pointer);
        window.setContentView(Some(&content));
        Some(Self {
            window,
            content,
            pointer,
            running,
            waiting,
            total,
            rendered: None,
        })
    }

    fn show(&mut self, next: Rendered) -> bool {
        if self.rendered == Some(next) && self.window.isVisible() {
            return false;
        }
        let Layout {
            frame,
            camera_gap,
            band,
            attached,
        } = next.layout;
        self.window
            .setFrame_display(rect(frame.x, frame.y, frame.width, frame.height), true);
        self.pointer
            .setFrame(rect(0.0, 0.0, frame.width, frame.height));
        let edge = (frame.width - camera_gap) / 2.0;
        let text_y = (frame.height - band + (band - 18.0) / 2.0).max(0.0);
        self.running.setFrame(rect(0.0, text_y, edge, 18.0));
        self.waiting
            .setFrame(rect(edge + camera_gap, text_y, edge, 18.0));
        self.running.setStringValue(&NSString::from_str(&format!(
            "{} running",
            next.activity.running
        )));
        self.waiting.setStringValue(&NSString::from_str(&format!(
            "{} waiting",
            next.activity.waiting
        )));
        if next.pose == Pose::Open {
            let total = next.today.map_or_else(
                || "Today usage unavailable".to_owned(),
                |total| format!("{} tokens today", format_tokens(total)),
            );
            self.total.setFrame(rect(0.0, 17.0, frame.width, 20.0));
            self.total.setStringValue(&NSString::from_str(&total));
            self.total.setHidden(false);
        } else {
            self.total.setHidden(true);
        }
        if let Some(layer) = self.content.layer() {
            layer.setBackgroundColor(Some(&NSColor::blackColor().CGColor()));
            layer.setMasksToBounds(true);
            layer.setMaskedCorners(if attached {
                CACornerMask::LayerMinXMinYCorner | CACornerMask::LayerMaxXMinYCorner
            } else {
                CACornerMask::all()
            });
            layer.setCornerRadius(if next.pose != Pose::Open && !attached {
                frame.height / 2.0
            } else {
                12.0
            });
        }
        self.window.setHasShadow(next.pose == Pose::Open);
        if !self.window.isVisible() {
            self.window.orderFrontRegardless();
        }
        self.rendered = Some(next);
        true
    }

    fn hide(&mut self) -> bool {
        let visible = self.window.isVisible();
        if visible {
            self.window.orderOut(None);
        }
        self.pointer.ivars().hovering.set(false);
        self.pointer.ivars().clicked.set(false);
        self.rendered = None;
        visible
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.hide();
    }
}

#[derive(Serialize)]
pub(super) struct NotchStatus {
    activity: Activity,
    pose: Pose,
    frame: Option<Rect>,
    attached: bool,
    visible: bool,
    key_window: bool,
    today: Option<u128>,
}

pub(super) struct Notch {
    home: PathBuf,
    watcher: Option<Watcher>,
    panel: Option<Panel>,
    activity: Activity,
    pose: Pose,
    close_at: Option<Instant>,
}

impl Notch {
    pub(super) fn new(home: PathBuf) -> Self {
        Self {
            home,
            watcher: None,
            panel: None,
            activity: Activity::default(),
            pose: Pose::Closed,
            close_at: None,
        }
    }

    pub(super) fn update(
        &mut self,
        ctx: &Context,
        frame: &eframe::Frame,
        mode: NotchMode,
        today: Option<u128>,
    ) -> bool {
        if mode == NotchMode::Off {
            self.watcher = None;
            self.activity = Activity::default();
            return self.hide();
        }
        if self.watcher.is_none() {
            self.watcher = Watcher::start(self.home.clone(), ctx.clone()).ok();
        }
        if let Some(watcher) = &self.watcher {
            while let Ok(activity) = watcher.updates.try_recv() {
                self.activity = activity;
            }
        }
        if !self.activity.active() {
            return self.hide();
        }
        if self.panel.is_none() {
            self.panel = Panel::new(ctx);
        }
        let Some(panel) = &mut self.panel else {
            return false;
        };
        let now = Instant::now();
        let pointer = panel.pointer.ivars();
        let hovering = pointer.hovering.get();
        if pointer.clicked.replace(false) {
            self.pose = if self.pose == Pose::Open {
                Pose::Peek
            } else {
                Pose::Open
            };
            self.close_at = None;
        }
        if hovering {
            self.close_at = None;
            if self.pose == Pose::Closed {
                self.pose = Pose::Peek;
            }
        } else if self.pose != Pose::Closed {
            let close_at = *self.close_at.get_or_insert(now + LEAVE_DELAY);
            if close_at <= now {
                self.pose = Pose::Closed;
                self.close_at = None;
            } else {
                ctx.request_repaint_after(close_at - now);
            }
        }
        let Some(layout) =
            active_screen(frame).and_then(|native| layout(screen(&native), mode, self.pose))
        else {
            return panel.hide();
        };
        panel.show(Rendered {
            layout,
            pose: self.pose,
            activity: self.activity,
            today: today.filter(|_| self.pose == Pose::Open),
        })
    }

    fn hide(&mut self) -> bool {
        self.pose = Pose::Closed;
        self.close_at = None;
        self.panel.as_mut().is_some_and(Panel::hide)
    }

    pub(super) fn benchmark_hover(&self, value: bool) {
        if let Some(panel) = &self.panel {
            panel.pointer.ivars().hover(value);
        }
    }

    pub(super) fn benchmark_click(&self) {
        if let Some(panel) = &self.panel {
            panel.pointer.ivars().click();
        }
    }

    pub(super) fn status(&self) -> NotchStatus {
        let visible = self
            .panel
            .as_ref()
            .is_some_and(|panel| panel.window.isVisible());
        NotchStatus {
            activity: self.activity,
            pose: self.pose,
            frame: self
                .panel
                .as_ref()
                .filter(|_| visible)
                .map(|panel| bounds(panel.window.frame())),
            attached: self
                .panel
                .as_ref()
                .and_then(|panel| panel.rendered)
                .is_some_and(|draw| draw.layout.attached),
            visible,
            key_window: self
                .panel
                .as_ref()
                .is_some_and(|panel| panel.window.isKeyWindow()),
            today: self
                .panel
                .as_ref()
                .and_then(|panel| panel.rendered)
                .and_then(|draw| draw.today),
        }
    }
}
