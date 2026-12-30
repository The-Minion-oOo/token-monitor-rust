//! Where a Linux desktop has the files of the app, and how its windows start there.

use super::scanner;
use eframe::egui::{IconData, ViewportBuilder};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::{env, io};

/// The folder with everything that the app keeps.
pub(in crate::windows) fn app_data(_home: &Path) -> io::Result<PathBuf> {
    crate::linux::default_profile()
        .ok_or_else(|| io::Error::other("The application state folder is unavailable."))
}

/// The scanner beside this program, also inside an AppImage, or an installed one.
pub(in crate::windows) fn bundled_scanner(_home: &Path) -> io::Result<PathBuf> {
    let bundled = env::current_exe()?.with_file_name("tokscale");
    if bundled.is_file() {
        return Ok(bundled);
    }
    scanner("tokscale".into())
}

/// The desktop knows a window of the app by this name, and shows its icon in lists of windows.
pub(in crate::windows) fn window(window: ViewportBuilder) -> ViewportBuilder {
    const SIZE: u16 = 128;
    static ICON: OnceLock<Arc<IconData>> = OnceLock::new();
    let icon = ICON.get_or_init(|| {
        Arc::new(IconData {
            rgba: crate::desktop_look::marks::app_icon(SIZE, false),
            width: SIZE.into(),
            height: SIZE.into(),
        })
    });
    window
        .with_app_id(crate::linux::APP_ID)
        .with_icon(icon.clone())
}

/// Wayland tells no window where it is and moves none, so the app keeps its place and floats
/// through X11 where the desktop has both.
pub(in crate::windows) fn event_loop() -> Option<eframe::EventLoopBuilderHook> {
    crate::windows::system::uses_x11().then(|| {
        Box::new(
            |builder: &mut eframe::EventLoopBuilder<eframe::UserEvent>| {
                winit::platform::x11::EventLoopBuilderExtX11::with_x11(builder);
            },
        ) as eframe::EventLoopBuilderHook
    })
}
