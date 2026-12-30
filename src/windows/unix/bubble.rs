//! The floating bubble needs a window of its own kind, which this system doesn't have here yet.

use super::{Event, Layout, Readout};

pub(super) struct Window;

impl Window {
    pub(super) fn new(_benchmark: bool, _action: impl Fn(Event) + 'static) -> Option<Self> {
        None
    }

    pub(super) fn update(&mut self, _layout: &Layout, _data: Readout) {}

    pub(super) fn keep_above_taskbar(&mut self, _enabled: bool) {}

    pub(super) fn settle(&mut self) {}

    pub(super) fn restore(&mut self, _layout: &Layout) {}
}
