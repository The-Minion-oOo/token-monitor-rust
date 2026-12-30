//! The Edge Dock needs a window of its own kind, which this system doesn't have here yet.

use super::places::Home;
use super::{Event, Item, Layout, Readouts, rail_motion};

pub(super) struct Window;

impl Window {
    pub(super) fn new(
        _benchmark: bool,
        _home: Home,
        _on_open: impl Fn(Item) + 'static,
        _tell: impl Fn(Event) + 'static,
    ) -> Option<Self> {
        None
    }

    pub(super) fn update(
        &mut self,
        _layout: &Layout,
        _data: Readouts,
        _motion: rail_motion::Style,
    ) {
    }

    pub(super) fn is_seen(&self) -> bool {
        false
    }
}
