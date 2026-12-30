//! What Linux and macOS answer in the same way.

use crate::windows::native::HWND;
use eframe::egui::Context;
use std::path::Path;
use std::process::{Command, Stdio};

pub(in crate::windows) fn is_visible(ctx: &Context, _window: HWND) -> bool {
    ctx.input(|input| input.viewport().visible() != Some(false))
}

pub(in crate::windows) fn is_minimized(ctx: &Context, _window: HWND) -> bool {
    ctx.input(|input| input.viewport().minimized == Some(true))
}

pub(in crate::windows) fn is_in_front(ctx: &Context, window: HWND) -> bool {
    let front = ctx.input(|input| input.focused);
    front && is_visible(ctx, window) && !is_minimized(ctx, window)
}

/// The name this computer has on the network.
pub(in crate::windows) fn host_name() -> Option<String> {
    let name = rustix::system::uname().nodename().to_str().ok()?.to_owned();
    (!name.is_empty()).then_some(name)
}

/// The version of the kernel.
pub(in crate::windows) fn version() -> Option<[u64; 3]> {
    let kernel = rustix::system::uname();
    let mut numbers = kernel
        .release()
        .to_str()
        .ok()?
        .split(|letter: char| !letter.is_ascii_digit())
        .map(str::parse);
    let mut next = || numbers.next()?.ok();
    Some([next()?, next()?, next().unwrap_or(0)])
}

/// Shows a folder in the file manager.
pub(in crate::windows) fn open(path: &Path) -> bool {
    let program = if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else {
        "xdg-open"
    };
    let mut command = Command::new(program);
    let streams = command
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let Ok(mut child) = streams.spawn() else {
        return false;
    };
    // It hands the folder on and ends, which has to be waited for.
    let waiting = std::thread::Builder::new().name("open folder".into());
    waiting.spawn(move || child.wait()).is_ok()
}

pub(in crate::windows) fn wsl_installed() -> bool {
    false
}
