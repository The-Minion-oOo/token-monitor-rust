//! Only Windows has a taskbar to stay above.

use crate::windows::native::HWND;

pub(in crate::windows::chrome) struct Above(HWND);

impl Above {
    pub(in crate::windows::chrome) fn open(_window: HWND) -> Option<Self> {
        None
    }

    pub(in crate::windows::chrome) fn window(&self) -> HWND {
        self.0
    }
}
