use crate::desktop_locale::{self, Language};
use crate::desktop_ui::format_tokens;
use crate::notch_geometry::{Layout, NotchMode, Pose, Screen, layout};
use crate::screen_geometry::Rect;
use crate::session_activity::{Activity, CodexActivity};
use chrono::Utc;
use eframe::egui::Context;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSScreen, NSTextField};
use objc2_foundation::NSString;
use objc2_quartz_core::CACornerMask;
use serde::Serialize;
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TrySendError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::panel::{AccessibleControl, NativePanel, bounds, rect};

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

struct Panel {
    surface: NativePanel,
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
    language: Language,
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
        let surface = NativePanel::new(ctx, mtm, "Toggle Codex activity in the Notch Panel");
        let running = surface.label(mtm, 13.0);
        let waiting = surface.label(mtm, 13.0);
        let total = surface.label(mtm, 13.0);
        Some(Self {
            surface,
            running,
            waiting,
            total,
            rendered: None,
        })
    }

    fn show(&mut self, next: Rendered) -> bool {
        if self.rendered == Some(next) && self.surface.window.isVisible() {
            return false;
        }
        let Layout {
            frame,
            camera_gap,
            band,
            attached,
        } = next.layout;
        self.surface.resize(frame);
        let edge = (frame.width - camera_gap) / 2.0;
        let text_y = (frame.height - band + (band - 18.0) / 2.0).max(0.0);
        self.running.setFrame(rect(0.0, text_y, edge, 18.0));
        self.waiting
            .setFrame(rect(edge + camera_gap, text_y, edge, 18.0));
        let language = next.language;
        let counted = |text, count: usize| language.fill(text, &[("count", &count)]);
        self.running.setStringValue(&NSString::from_str(&counted(
            "{count} running",
            next.activity.running,
        )));
        self.waiting.setStringValue(&NSString::from_str(&counted(
            "{count} waiting",
            next.activity.waiting,
        )));
        if next.pose == Pose::Open {
            let total = next.today.map_or_else(
                || {
                    language
                        .phrase("Today\u{2019}s usage is unavailable")
                        .to_owned()
                },
                |total| {
                    language.fill(
                        "{tokens} tokens today",
                        &[("tokens", &format_tokens(total))],
                    )
                },
            );
            self.total.setFrame(rect(0.0, 17.0, frame.width, 20.0));
            self.total.setStringValue(&NSString::from_str(&total));
            self.total.setHidden(false);
        } else {
            self.total.setHidden(true);
        }
        let corners = if attached {
            CACornerMask::LayerMinXMinYCorner | CACornerMask::LayerMaxXMinYCorner
        } else {
            CACornerMask::all()
        };
        let radius = if next.pose != Pose::Open && !attached {
            frame.height / 2.0
        } else {
            12.0
        };
        self.surface.show(radius, corners, next.pose == Pose::Open);
        self.rendered = Some(next);
        true
    }

    fn hide(&mut self) -> bool {
        self.rendered = None;
        self.surface.hide()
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
    accessibility: Option<AccessibleControl>,
}

pub(super) struct Notch {
    home: PathBuf,
    watcher: Option<Watcher>,
    panel: Option<Panel>,
    activity: Activity,
    pose: Pose,
    accessible_open: bool,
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
            accessible_open: false,
            close_at: None,
        }
    }

    pub(super) fn update(
        &mut self,
        ctx: &Context,
        native: Option<&NSScreen>,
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
        let hovering = panel.surface.is_hovered();
        let clicked = panel.surface.take_click();
        if panel.surface.take_press() {
            self.accessible_open = self.pose != Pose::Open;
            self.pose = if self.accessible_open {
                Pose::Open
            } else {
                Pose::Closed
            };
            self.close_at = None;
        } else if clicked {
            self.accessible_open = false;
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
        } else if self.pose != Pose::Closed && !self.accessible_open {
            let close_at = *self.close_at.get_or_insert(now + LEAVE_DELAY);
            if close_at <= now {
                self.pose = Pose::Closed;
                self.close_at = None;
            } else {
                ctx.request_repaint_after(close_at - now);
            }
        }
        let Some(layout) = native.and_then(|native| layout(screen(native), mode, self.pose)) else {
            return panel.hide();
        };
        panel.show(Rendered {
            layout,
            pose: self.pose,
            activity: self.activity,
            today: today.filter(|_| self.pose == Pose::Open),
            language: desktop_locale::language_of(ctx),
        })
    }

    fn hide(&mut self) -> bool {
        self.pose = Pose::Closed;
        self.accessible_open = false;
        self.close_at = None;
        self.panel.as_mut().is_some_and(Panel::hide)
    }

    pub(super) fn benchmark_hover(&self, value: bool) {
        if let Some(panel) = &self.panel {
            panel.surface.hover(value);
        }
    }

    pub(super) fn benchmark_click(&self) {
        if let Some(panel) = &self.panel {
            panel.surface.click();
        }
    }

    pub(super) fn benchmark_press(&self) {
        if let Some(panel) = &self.panel {
            panel.surface.test_press();
        }
    }

    pub(super) fn status(&self) -> NotchStatus {
        let visible = self
            .panel
            .as_ref()
            .is_some_and(|panel| panel.surface.window.isVisible());
        NotchStatus {
            accessibility: self
                .panel
                .as_ref()
                .and_then(|panel| panel.surface.accessible_control()),
            activity: self.activity,
            pose: self.pose,
            frame: self
                .panel
                .as_ref()
                .filter(|_| visible)
                .map(|panel| bounds(panel.surface.window.frame())),
            attached: self
                .panel
                .as_ref()
                .and_then(|panel| panel.rendered)
                .is_some_and(|draw| draw.layout.attached),
            visible,
            key_window: self
                .panel
                .as_ref()
                .is_some_and(|panel| panel.surface.window.isKeyWindow()),
            today: self
                .panel
                .as_ref()
                .and_then(|panel| panel.rendered)
                .and_then(|draw| draw.today),
        }
    }
}
