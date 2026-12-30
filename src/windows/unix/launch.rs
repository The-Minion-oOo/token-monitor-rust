//! Where the app finds its files at the start. It also lets a second launch show the window that
//! already runs for the same profile.

use eframe::egui::{IconData, ViewportBuilder};
use sha2::{Digest, Sha256};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::{env, fs, io};

/// The folder with everything that the app keeps.
pub(super) fn app_data(_home: &Path) -> io::Result<PathBuf> {
    crate::linux::default_profile()
        .ok_or_else(|| io::Error::other("The application state folder is unavailable."))
}

/// The scanner that somebody chose. A name without a folder is one that the shell finds.
pub(super) fn scanner(path: PathBuf) -> io::Result<PathBuf> {
    match path.components().count() {
        1 => Ok(installed(&path).unwrap_or(path)),
        _ => std::path::absolute(path),
    }
}

fn installed(name: &Path) -> Option<PathBuf> {
    let paths = env::var_os("PATH")?;
    let mut files = env::split_paths(&paths).map(|folder| folder.join(name));
    files.find(|file| file.is_absolute() && file.is_file())
}

/// The scanner beside this program, also inside an AppImage, or an installed one.
pub(super) fn bundled_scanner(_home: &Path) -> io::Result<PathBuf> {
    let bundled = env::current_exe()?.with_file_name("tokscale");
    if bundled.is_file() {
        return Ok(bundled);
    }
    scanner("tokscale".into())
}

/// The desktop knows a window of the app by this name, and shows its icon in lists of windows.
pub(super) fn window(window: ViewportBuilder) -> ViewportBuilder {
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
pub(super) fn event_loop() -> Option<eframe::EventLoopBuilderHook> {
    let named = |name| env::var_os(name).is_some_and(|value| !value.is_empty());
    let both = named("DISPLAY") && named("WAYLAND_DISPLAY");
    both.then(|| {
        Box::new(
            |builder: &mut eframe::EventLoopBuilder<eframe::UserEvent>| {
                winit::platform::x11::EventLoopBuilderExtX11::with_x11(builder);
            },
        ) as eframe::EventLoopBuilderHook
    })
}

pub(super) struct Signal(PathBuf);

impl Signal {
    /// The socket lies in the user's own runtime folder. Its name only holds a hash of the
    /// profile folder, because a socket's path can't be long.
    pub(super) fn open(profile: &Path) -> Option<Self> {
        let profile = profile.canonicalize().ok()?;
        let hash = Sha256::digest(profile.as_os_str().as_encoded_bytes());
        let name: String = hash
            .iter()
            .take(8)
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let runtime = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        let folder = runtime.filter(|folder| folder.is_absolute() && folder.is_dir());
        let folder = folder.unwrap_or(profile);
        Some(Self(folder.join(format!("token-monitor-{name}.sock"))))
    }

    pub(super) fn notify(&self) {
        if let Ok(socket) = UnixDatagram::unbound() {
            let _ = socket.send_to(b"show", &self.0);
        }
    }

    /// Waits for the next launch. Only the app that holds the profile calls this.
    pub(super) fn wait(&self) -> bool {
        // One that a crash left behind belongs to nobody.
        let _ = fs::remove_file(&self.0);
        let Ok(socket) = UnixDatagram::bind(&self.0) else {
            return false;
        };
        socket.recv(&mut [0; 8]).is_ok()
    }
}
