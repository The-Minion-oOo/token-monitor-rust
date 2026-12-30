//! What the app asks Linux itself: its name and version, memory, addresses and folders to show.

use super::native::HWND;
use chrono::{DateTime, Utc};
use eframe::egui::Context;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde::Serialize;
use std::fs;
use std::io;
use std::net::Ipv4Addr;
use std::path::Path;
use std::process::{Command, Stdio};

/// Whether the app runs through X11, also inside a Wayland desktop.
pub(super) fn uses_x11() -> bool {
    std::env::var_os("DISPLAY").is_some_and(|display| !display.is_empty())
}

/// Wayland hides no window, and without a tray icon nothing would bring it back.
pub(super) fn can_hide(tray_missing: bool) -> bool {
    // Tests have no display.
    cfg!(test) || uses_x11() && !tray_missing
}

/// Whether the dock and the bubble have windows here. Wayland places no window where the app
/// wants it.
pub(super) fn has_small_windows() -> bool {
    cfg!(test) || uses_x11()
}

/// What the desktop shows of the app, for a check with generated data.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Shown {
    backend: &'static str,
    window_id: Option<u64>,
    visible: bool,
    tray: bool,
    start_at_login: Option<bool>,
}

impl Shown {
    pub(super) fn of(
        frame: &eframe::Frame,
        visible: bool,
        tray: bool,
        start_at_login: Option<bool>,
    ) -> Option<Self> {
        let (backend, window_id) = match frame.window_handle().ok()?.as_raw() {
            RawWindowHandle::Xlib(handle) => ("x11", Some(handle.window)),
            RawWindowHandle::Xcb(handle) => ("x11", Some(handle.window.get().into())),
            RawWindowHandle::Wayland(_) => ("wayland", None),
            _ => return None,
        };
        Some(Self {
            backend,
            window_id,
            visible,
            tray,
            start_at_login,
        })
    }
}

/// What Node.js calls this system.
pub(super) const PLATFORM: &str = "linux";
pub(super) const NAME: &str = "Linux";

pub(super) fn is_visible(ctx: &Context, _window: HWND) -> bool {
    ctx.input(|input| input.viewport().visible() != Some(false))
}

pub(super) fn is_minimized(ctx: &Context, _window: HWND) -> bool {
    ctx.input(|input| input.viewport().minimized == Some(true))
}

pub(super) fn is_in_front(ctx: &Context, window: HWND) -> bool {
    let front = ctx.input(|input| input.focused);
    front && is_visible(ctx, window) && !is_minimized(ctx, window)
}

/// The name this computer has on the network.
pub(super) fn host_name() -> Option<String> {
    let name = rustix::system::uname().nodename().to_str().ok()?.to_owned();
    (!name.is_empty()).then_some(name)
}

/// Such as "Ubuntu 24.04.2 LTS", as the distribution writes it.
pub(super) fn full_name() -> String {
    let files = ["/etc/os-release", "/usr/lib/os-release"];
    let text = files.iter().find_map(|file| fs::read_to_string(file).ok());
    let value = |key: &str| {
        let text = text.as_deref()?;
        let line = text.lines().find_map(|line| line.strip_prefix(key))?;
        let value = line.strip_prefix('=')?.trim_matches(['"', '\'']).trim();
        (!value.is_empty()).then(|| value.to_owned())
    };
    let name = value("PRETTY_NAME").or_else(|| value("NAME"));
    name.unwrap_or_else(|| NAME.into())
}

/// The version of the kernel.
pub(super) fn version() -> Option<[u64; 3]> {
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

/// When this process started, and the CPU time it has used in 100 ns ticks.
pub(super) fn process_times() -> Option<(Option<DateTime<Utc>>, u64)> {
    let started = crate::platform::process_start(std::process::id());
    let text = fs::read_to_string("/proc/self/stat").ok()?;
    // The name before the last bracket can have any characters.
    let fields = text.rsplit_once(')')?.1;
    let mut times = fields.split_whitespace().skip(11).map(str::parse::<u64>);
    let ticks = times.next()?.ok()? + times.next()?.ok()?;
    let second = rustix::param::clock_ticks_per_second().max(1);
    let started = started.and_then(DateTime::from_timestamp_millis);
    Some((started, ticks * 10_000_000 / second))
}

/// The values of these keys in MB, from a file of the kernel that has them in KB.
fn megabytes<const N: usize>(file: &str, keys: [&str; N]) -> Option<[f64; N]> {
    let text = fs::read_to_string(file).ok()?;
    let read = |key: &str| {
        let line = text.lines().find_map(|line| line.strip_prefix(key))?;
        let number = line.strip_prefix(':')?.trim().strip_suffix("kB")?;
        number.trim().parse::<f64>().ok()
    };
    let values = keys.map(|key| read(key).map(|kilobytes| kilobytes / 1024.0));
    values
        .iter()
        .all(Option::is_some)
        .then(|| values.map(Option::unwrap_or_default))
}

/// The memory in use, its peak, and the part that no other process shares, in MB.
pub(super) fn process_memory() -> Option<[f64; 3]> {
    megabytes("/proc/self/status", ["VmRSS", "VmHWM", "RssAnon"])
}

/// Total and free memory in MB.
pub(super) fn memory() -> Option<[f64; 2]> {
    megabytes("/proc/meminfo", ["MemTotal", "MemAvailable"])
}

/// Shows a folder in the file manager.
pub(super) fn open(path: &Path) -> bool {
    let mut command = Command::new("xdg-open");
    let streams = command
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let Ok(mut child) = streams.spawn() else {
        return false;
    };
    // It hands the folder on and ends, which has to be waited for.
    let waiting = std::thread::Builder::new().name("xdg-open".into());
    waiting.spawn(move || child.wait()).is_ok()
}

/// The IPv4 addresses of this computer.
pub(super) fn addresses() -> io::Result<Vec<Ipv4Addr>> {
    Ok(local_addresses(&fs::read_to_string("/proc/net/fib_trie")?))
}

/// The kernel writes an address on a line of its own, and what it is on the next ones.
fn local_addresses(table: &str) -> Vec<Ipv4Addr> {
    let mut last = None;
    let mut addresses = Vec::new();
    for line in table.lines().map(str::trim) {
        if let Some(address) = line.strip_prefix("|-- ") {
            last = address.parse().ok();
        } else if line.starts_with("/32 host LOCAL")
            && let Some(address) = last
            && !addresses.contains(&address)
        {
            addresses.push(address);
        }
    }
    addresses
}

pub(super) fn wsl_installed() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_addresses_of_this_computer_are_listed() {
        let table = "Main:\n  +-- 0.0.0.0/0 3 0 5\n     |-- 0.0.0.0\n        /0 universe UNICAST\n     \
                     +-- 192.168.1.0/24 2 0 2\n        |-- 192.168.1.0\n           /24 link UNICAST\n        \
                     |-- 192.168.1.20\n           /32 host LOCAL\n        |-- 192.168.1.255\n           \
                     /32 link BROADCAST\nLocal:\n        |-- 192.168.1.20\n           /32 host LOCAL\n";
        assert_eq!(local_addresses(table), [Ipv4Addr::new(192, 168, 1, 20)]);
        assert!(local_addresses("").is_empty());
    }

    #[test]
    fn the_kernel_tells_about_this_process() {
        let [resident, peak, own] = process_memory().unwrap();
        assert!(resident > 0.0 && peak >= resident && own > 0.0);
        let [total, free] = memory().unwrap();
        assert!(total > free && free > 0.0);
        assert!(process_times().unwrap().0.is_some());
        assert!(version().unwrap()[0] > 2);
        assert!(!full_name().is_empty() && host_name().is_some());
    }
}
