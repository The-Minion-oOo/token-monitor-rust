//! What the app asks Linux itself: its name and version, memory, addresses and folders to show.

#[path = "window_facts.rs"]
mod window_facts;

use chrono::{DateTime, Utc};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde::Serialize;
use std::fs;
use std::io;
use std::net::Ipv4Addr;

pub(super) use window_facts::*;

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

/// The IPv4 addresses of this computer.
pub(super) fn addresses() -> io::Result<Vec<Ipv4Addr>> {
    Ok(local_addresses(&fs::read_to_string("/proc/net/fib_trie")?))
}

/// The addresses of this computer, each with the hardware address of the router in its network.
/// The kernel remembers these routers. Nothing is sent to find them.
pub(super) fn routers() -> io::Result<Vec<(Ipv4Addr, [u8; 6])>> {
    let routes = fs::read_to_string("/proc/net/route")?;
    let neighbors = fs::read_to_string("/proc/net/arp")?;
    let with_router = |address| Some((address, router(&routes, &neighbors, address)?));
    Ok(addresses()?.into_iter().filter_map(with_router).collect())
}

/// Interface, destination, gateway and mask. Numbers have the byte order of this computer.
fn routes(table: &str) -> impl Iterator<Item = (&str, u32, u32, u32)> {
    table.lines().skip(1).filter_map(|line| {
        let fields: Vec<_> = line.split_whitespace().collect();
        let number = |at: usize| u32::from_str_radix(fields.get(at)?, 16).ok();
        Some((fields[0], number(1)?, number(2)?, number(7)?))
    })
}

/// The interface with the smallest network that an address is in.
fn interface(table: &str, address: Ipv4Addr) -> Option<&str> {
    let own = u32::from_ne_bytes(address.octets());
    let around = routes(table).filter(|(_, network, gateway, mask)| {
        *gateway == 0 && *mask != 0 && own & mask == *network
    });
    let found = around.max_by_key(|(.., mask)| mask.count_ones());
    found.map(|(interface, ..)| interface)
}

/// The addresses that can be from Tailscale. Its interface has no network in the main table, and
/// any other one with an address from the same range does.
pub(super) fn tailscale() -> io::Result<Vec<Ipv4Addr>> {
    let interfaces = fs::read_to_string("/proc/net/dev")?;
    let mut names = interfaces.lines().map(str::trim_start);
    if !names.any(|name| name.starts_with("tailscale")) {
        return Ok(Vec::new());
    }
    let table = fs::read_to_string("/proc/net/route")?;
    let mut found = addresses()?;
    found.retain(|address| {
        interface(&table, *address).is_none_or(|name| name.starts_with("tailscale"))
    });
    Ok(found)
}

fn router(table: &str, neighbors: &str, address: Ipv4Addr) -> Option<[u8; 6]> {
    let interface = interface(table, address)?;
    let (_, _, gateway, _) = routes(table)
        .find(|(name, network, gateway, _)| *name == interface && *network == 0 && *gateway != 0)?;
    let gateway = Ipv4Addr::from(gateway.to_ne_bytes()).to_string();
    let line = neighbors.lines().skip(1).find(|line| {
        let mut fields = line.split_whitespace();
        fields.next() == Some(&gateway) && fields.next_back() == Some(interface)
    })?;
    let mut hardware = [0; 6];
    let mut parts = line.split_whitespace().nth(3)?.split(':');
    for byte in &mut hardware {
        *byte = u8::from_str_radix(parts.next()?, 16).ok()?;
    }
    (hardware != [0; 6]).then_some(hardware)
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
    #[cfg(target_endian = "little")]
    fn the_router_belongs_to_the_network_of_the_address() {
        let routes = "Iface Destination Gateway Flags RefCnt Use Metric Mask MTU Window IRTT\n\
                      wlan0 00000000 0101A8C0 0003 0 0 600 00000000 0 0 0\n\
                      wlan0 0001A8C0 00000000 0001 0 0 600 00FFFFFF 0 0 0\n\
                      docker0 000011AC 00000000 0001 0 0 0 0000FFFF 0 0 0\n";
        let neighbors = "IP address HW type Flags HW address Mask Device\n\
                         192.168.1.1 0x1 0x2 00:11:22:33:44:55 * eth9\n\
                         192.168.1.1 0x1 0x2 0a:1b:2c:3d:4e:5f * wlan0\n";
        let home = Ipv4Addr::new(192, 168, 1, 20);
        let known = Some([0x0a, 0x1b, 0x2c, 0x3d, 0x4e, 0x5f]);
        assert_eq!(router(routes, neighbors, home), known);
        assert_eq!(router(routes, "", home), None);
        assert_eq!(
            router(routes, neighbors, Ipv4Addr::new(172, 17, 0, 1)),
            None
        );
        assert_eq!(router("", "", home), None);
        assert_eq!(interface(routes, home), Some("wlan0"));
        assert_eq!(interface(routes, Ipv4Addr::new(100, 64, 0, 1)), None);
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
