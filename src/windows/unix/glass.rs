//! Only Windows blurs what is behind the dock. Without that its background carries the text.

use super::shape::Outline;
use crate::windows::native::HWND;
use crate::windows::surface::Rect;

pub(super) struct Glass;

impl Glass {
    pub(super) fn open() -> Option<Self> {
        None
    }

    pub(super) fn place(&mut self, _dock: HWND, _at: Rect, _outlines: Vec<Outline>) -> bool {
        false
    }

    pub(super) fn hide(&self) {}
}
