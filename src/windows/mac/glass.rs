//! The frosted material behind the dock, cut to its outline.

use super::shape::Outline;
use crate::windows::material;
use crate::windows::native::{HWND, window};
use crate::windows::surface::{Rect, panel, shapes, to_points};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSPanel, NSVisualEffectView, NSWindowOrderingMode};

pub(super) struct Glass {
    panel: Retained<NSPanel>,
    view: Retained<NSVisualEffectView>,
    outlines: Vec<Outline>,
}

impl Glass {
    pub(super) fn open() -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        if !crate::windows::dashboard_backdrop::transparency_allowed() {
            return None;
        }
        let (panel, view) = (panel(mtm), material::view(mtm));
        panel.setIgnoresMouseEvents(true);
        panel.setContentView(Some(&view));
        Some(Self {
            panel,
            view,
            outlines: Vec::new(),
        })
    }

    /// Shows the material right below the dock.
    pub(super) fn place(&mut self, dock: HWND, at: Rect, outlines: Vec<Outline>) -> bool {
        let frame = to_points(at);
        self.panel.setFrame_display(frame, false);
        if self.outlines != outlines {
            let Some(pixels) = shapes(&outlines, at.width, at.height) else {
                return false;
            };
            let size = [at.width, at.height];
            if !material::mask(&self.view, pixels, size, frame.size) {
                return false;
            }
            self.outlines = outlines;
        }
        let Some(dock) = window(dock) else {
            return false;
        };
        let below = NSWindowOrderingMode::Below;
        self.panel
            .orderWindow_relativeTo(below, dock.windowNumber());
        true
    }

    pub(super) fn hide(&self) {
        self.panel.orderOut(None);
    }
}

impl Drop for Glass {
    fn drop(&mut self) {
        self.panel.orderOut(None);
        self.panel.close();
    }
}
