//! What the app asks macOS itself: its name, memory and addresses.

#[path = "../unix/window_facts.rs"]
mod window_facts;

use chrono::{DateTime, Utc};
use libc::{c_int, c_void};
use serde::Serialize;
use std::io;
use std::net::Ipv4Addr;
pub(super) use window_facts::*;

/// The menu bar is always there.
pub(super) fn can_hide(_tray_missing: bool) -> bool {
    true
}

pub(super) fn has_small_windows() -> bool {
    true
}

/// What macOS shows of the app, for a check with generated data.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Shown {
    backend: &'static str,
    visible: bool,
    tray: bool,
    start_at_login: Option<bool>,
}

impl Shown {
    pub(super) fn of(
        _frame: &eframe::Frame,
        visible: bool,
        tray: bool,
        start_at_login: Option<bool>,
    ) -> Option<Self> {
        Some(Self {
            backend: "appkit",
            visible,
            tray,
            start_at_login,
        })
    }
}

/// What Node.js calls this system.
pub(super) const PLATFORM: &str = "darwin";
pub(super) const NAME: &str = "macOS";

/// Such as "macOS 15.6".
pub(super) fn full_name() -> String {
    let (name, version) = crate::this_system::os();
    format!("{name} {version}").trim_end().to_owned()
}

fn usage() -> Option<libc::rusage> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // The call fills the whole structure when it succeeds.
    unsafe {
        (libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) == 0).then(|| usage.assume_init())
    }
}

/// When this process started, and the CPU time it has used in 100 ns ticks.
pub(super) fn process_times() -> Option<(Option<DateTime<Utc>>, u64)> {
    let usage = usage()?;
    let ticks =
        |time: libc::timeval| time.tv_sec as u64 * 10_000_000 + u64::from(time.tv_usec as u32) * 10;
    let started = crate::platform::process_start(std::process::id());
    let started = started.and_then(DateTime::from_timestamp_millis);
    Some((started, ticks(usage.ru_utime) + ticks(usage.ru_stime)))
}

const MEGABYTE: f64 = 1024.0 * 1024.0;

/// The memory in use, its peak, and the part that Activity Monitor counts for this app, in MB.
pub(super) fn process_memory() -> Option<[f64; 3]> {
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
    // The buffer has the type of the version that is asked for.
    let info = unsafe {
        let own = std::process::id() as c_int;
        let read = libc::proc_pid_rusage(own, libc::RUSAGE_INFO_V4, info.as_mut_ptr().cast());
        (read == 0).then(|| info.assume_init())?
    };
    let peak = usage()?.ru_maxrss as f64;
    Some([
        info.ri_resident_size as f64 / MEGABYTE,
        peak / MEGABYTE,
        info.ri_phys_footprint as f64 / MEGABYTE,
    ])
}

/// Total and free memory in MB.
pub(super) fn memory() -> Option<[f64; 2]> {
    let mut total = 0_u64;
    let mut size = size_of::<u64>();
    let mut pages = std::mem::MaybeUninit::<libc::vm_statistics64>::zeroed();
    let mut count = libc::HOST_VM_INFO64_COUNT;
    // Both calls get the size of what they write to.
    let pages = unsafe {
        let total: *mut c_void = (&raw mut total).cast();
        let name = c"hw.memsize".as_ptr();
        #[allow(deprecated)]
        let host = libc::mach_host_self();
        let known = libc::sysctlbyname(name, total, &mut size, std::ptr::null_mut(), 0) == 0;
        let kind = libc::HOST_VM_INFO64;
        let read = libc::host_statistics64(host, kind, pages.as_mut_ptr().cast(), &mut count) == 0;
        (known && read).then(|| pages.assume_init())?
    };
    // macOS drops the inactive pages whenever an app needs memory.
    let free = u64::from(pages.free_count) + u64::from(pages.inactive_count);
    let free = free * rustix::param::page_size() as u64;
    Some([total as f64 / MEGABYTE, free as f64 / MEGABYTE])
}

/// The IPv4 addresses of this computer.
pub(super) fn addresses() -> io::Result<Vec<Ipv4Addr>> {
    addresses_of(|_| true)
}

/// The addresses that can be from Tailscale. It has a tunnel, in a network of its own.
pub(super) fn tailscale() -> io::Result<Vec<Ipv4Addr>> {
    addresses_of(|entry| {
        let name = unsafe { std::ffi::CStr::from_ptr(entry.ifa_name) };
        let mask = entry.ifa_netmask.cast::<libc::sockaddr_in>();
        name.to_bytes().starts_with(b"utun")
            && !mask.is_null()
            && unsafe { mask.read_unaligned() }.sin_addr.s_addr == u32::MAX
    })
}

fn addresses_of(wanted: impl Fn(&libc::ifaddrs) -> bool) -> io::Result<Vec<Ipv4Addr>> {
    let mut first = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut first) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut found = Vec::new();
    let mut next = first;
    // The list stays as it is until it is freed below.
    while let Some(entry) = unsafe { next.as_ref() } {
        next = entry.ifa_next;
        let Some(address) = (unsafe { entry.ifa_addr.as_ref() }) else {
            continue;
        };
        if i32::from(address.sa_family) != libc::AF_INET || !wanted(entry) {
            continue;
        }
        let address = unsafe { entry.ifa_addr.cast::<libc::sockaddr_in>().read_unaligned() };
        let address = Ipv4Addr::from(u32::from_be(address.sin_addr.s_addr));
        if !found.contains(&address) {
            found.push(address);
        }
    }
    unsafe { libc::freeifaddrs(first) };
    Ok(found)
}

/// This version doesn't look for the router on a Mac, so a Hub there stays with the address that
/// was chosen.
pub(super) fn routers() -> io::Result<Vec<(Ipv4Addr, [u8; 6])>> {
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_tells_about_this_process() {
        let [resident, peak, own] = process_memory().unwrap();
        assert!(resident > 0.0 && peak > 0.0 && own > 0.0);
        let [total, free] = memory().unwrap();
        assert!(total > free && free > 0.0);
        assert!(process_times().unwrap().0.is_some());
        assert!(version().unwrap()[0] > 20);
        assert!(full_name().starts_with("macOS 1") || full_name().starts_with("macOS 2"));
        assert!(addresses().unwrap().contains(&Ipv4Addr::LOCALHOST));
    }
}
