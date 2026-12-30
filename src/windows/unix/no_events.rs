//! What Windows tells the small windows of the app, and the other systems don't.

/// Nothing tells these windows yet that the computer is locked, so they always count as seen.
pub(in crate::windows) mod seen {
    use crate::windows::native::HWND;

    pub(in crate::windows) struct Watch;

    impl Watch {
        pub fn new(_window: HWND) -> Self {
            Self
        }
    }
}

/// The windows here are above the bars of the desktop by themselves.
pub(in crate::windows) mod taskbar {
    use crate::windows::native::HWND;

    pub(in crate::windows) const TIMER: usize = 21;

    pub(in crate::windows) fn nudge(_window: HWND) {}

    pub(in crate::windows) fn settled(_window: HWND) {}
}
