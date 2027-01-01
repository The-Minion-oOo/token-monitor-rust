//! What the app asks Windows itself: its name and version, memory, addresses and folders to show.

use chrono::{DateTime, Utc};
use eframe::egui::Context;
use std::io;
use std::net::Ipv4Addr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::{mem, slice};
use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
use windows_sys::Win32::Foundation::{
    ERROR_BUFFER_OVERFLOW, ERROR_INSUFFICIENT_BUFFER, ERROR_NO_DATA, ERROR_SUCCESS, FILETIME, HWND,
};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetAdaptersInfo, GetIpAddrTable, GetIpNetTable, IP_ADAPTER_INFO, IP_ADDR_STRING,
    MIB_IPADDR_DELETED, MIB_IPADDR_DISCONNECTED, MIB_IPADDRROW_XP, MIB_IPADDRTABLE,
    MIB_IPNETROW_LH, MIB_IPNETTABLE,
};
use windows_sys::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows_sys::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegGetValueW,
    RegOpenKeyExW,
};
use windows_sys::Win32::System::SystemInformation::{
    ComputerNamePhysicalDnsHostname, GetComputerNameExW, GlobalMemoryStatusEx, MEMORYSTATUSEX,
    OSVERSIONINFOW,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, IsIconic, IsWindowVisible, SW_SHOWNORMAL,
};
use windows_sys::w;

pub(super) fn is_visible(_ctx: &Context, window: HWND) -> bool {
    unsafe { IsWindowVisible(window) != 0 }
}

pub(super) fn is_minimized(_ctx: &Context, window: HWND) -> bool {
    unsafe { IsIconic(window) != 0 }
}

pub(super) fn is_in_front(ctx: &Context, window: HWND) -> bool {
    let front = unsafe { GetForegroundWindow() } == window;
    front && is_visible(ctx, window) && !is_minimized(ctx, window)
}

/// The taskbar or the tray always brings a hidden window back.
pub(super) fn can_hide(_tray_missing: bool) -> bool {
    true
}

/// Whether the dock and the bubble have windows here.
pub(super) fn has_small_windows() -> bool {
    true
}

/// What Node.js calls this system.
pub(super) const PLATFORM: &str = "win32";
pub(super) const NAME: &str = "Windows";

/// The name this computer has on the network.
pub(super) fn host_name() -> Option<String> {
    let mut name = [0_u16; 256];
    let mut length = name.len() as u32;
    let read = unsafe {
        GetComputerNameExW(
            ComputerNamePhysicalDnsHostname,
            name.as_mut_ptr(),
            &mut length,
        )
    };
    let name = name.get(..length as usize).filter(|_| read != 0);
    name.map(String::from_utf16_lossy)
}

/// Such as "Windows 11 26H2".
pub(super) fn full_name() -> String {
    let build = version().map_or(0, |version| version[2]);
    let name = if build >= 22_000 {
        "Windows 11"
    } else {
        "Windows 10"
    };
    let mut release = [0_u16; 32];
    let mut bytes = size_of_val(&release) as u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
            w!("DisplayVersion"),
            RRF_RT_REG_SZ,
            null_mut(),
            release.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    let release = String::from_utf16_lossy(&release);
    let release = release.trim_end_matches('\0');
    if read == ERROR_SUCCESS && !release.is_empty() {
        format!("{name} {release}")
    } else {
        name.to_owned()
    }
}

/// When this process started, and the CPU time it has used in 100 ns ticks.
pub(super) fn process_times() -> Option<(Option<DateTime<Utc>>, u64)> {
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
    let read = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    let [created, kernel, user] = [created, kernel, user]
        .map(|time| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime));
    let started = i64::try_from(created / 10)
        .ok()
        .and_then(|micros| DateTime::from_timestamp_micros(micros - 11_644_473_600_000_000));
    (read != 0).then_some((started, kernel + user))
}

fn megabytes(bytes: impl TryInto<u64>) -> f64 {
    bytes.try_into().unwrap_or_default() as f64 / (1024.0 * 1024.0)
}

/// Working set, its peak, and private memory in MB.
pub(super) fn process_memory() -> Option<[f64; 3]> {
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: size,
        ..Default::default()
    };
    // The extended counters start with the basic ones, and `cb` tells them apart.
    let read =
        unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut counters).cast(), size) };
    (read != 0).then(|| {
        [
            counters.WorkingSetSize,
            counters.PeakWorkingSetSize,
            counters.PrivateUsage,
        ]
        .map(megabytes)
    })
}

/// Total and free memory in MB.
pub(super) fn memory() -> Option<[f64; 2]> {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0)
        .then(|| [status.ullTotalPhys, status.ullAvailPhys].map(megabytes))
}

pub(super) fn version() -> Option<[u64; 3]> {
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    (unsafe { RtlGetVersion(&mut info) } >= 0)
        .then(|| [info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber].map(u64::from))
}

/// Shows a folder in Explorer.
pub(super) fn open(path: &Path) -> bool {
    let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // Shell extensions use the calling thread's apartment. Pass the terminated
    // folder path separately from the optional command arguments.
    unsafe {
        let initialized = CoInitializeEx(
            null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        );
        if initialized < 0 {
            return false;
        }
        let result = ShellExecuteW(
            null_mut(),
            w!("open"),
            path.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        );
        CoUninitialize();
        result as isize > 32
    }
}

/// The IPv4 addresses of this computer.
pub(super) fn addresses() -> io::Result<Vec<Ipv4Addr>> {
    let mut size = 0;
    let mut result = unsafe { GetIpAddrTable(null_mut(), &mut size, 0) };
    for _ in 0..3 {
        if result != ERROR_INSUFFICIENT_BUFFER {
            return Err(io::Error::from_raw_os_error(result as i32));
        }
        let offset = mem::offset_of!(MIB_IPADDRTABLE, table);
        let mut bytes = vec![0u32; (size as usize).div_ceil(mem::size_of::<u32>())];
        let table = bytes.as_mut_ptr().cast::<MIB_IPADDRTABLE>();
        // The buffer is aligned for the table's u32 members. The API may ask
        // for a larger buffer if the adapters change between the two calls.
        result = unsafe { GetIpAddrTable(table, &mut size, 0) };
        if result != 0 {
            continue;
        }
        let count = bytes.first().copied().unwrap_or_default() as usize;
        let capacity = (size as usize).saturating_sub(offset) / mem::size_of::<MIB_IPADDRROW_XP>();
        if (size as usize) < offset
            || count > capacity
            || size as usize > mem::size_of_val(bytes.as_slice())
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        // The API returns count initialized rows after the count field.
        let rows = unsafe {
            slice::from_raw_parts(
                table.cast::<u8>().add(offset).cast::<MIB_IPADDRROW_XP>(),
                count,
            )
        };
        let connected = rows
            .iter()
            .filter(|row| {
                u32::from(row.wType) & (MIB_IPADDR_DELETED | MIB_IPADDR_DISCONNECTED) == 0
            })
            .map(|row| Ipv4Addr::from(row.dwAddr.to_ne_bytes()));
        return Ok(connected.collect());
    }
    Err(io::Error::from_raw_os_error(result as i32))
}

/// Asks for a table that says how large it is. An empty one has no bytes.
fn table(ask: impl Fn(*mut u64, &mut u32) -> u32) -> io::Result<Vec<u64>> {
    let mut size = 0;
    let mut bytes: Vec<u64> = Vec::new();
    for _ in 0..4 {
        let result = ask(bytes.as_mut_ptr(), &mut size);
        match result {
            ERROR_SUCCESS => return Ok(bytes),
            ERROR_NO_DATA => return Ok(Vec::new()),
            ERROR_INSUFFICIENT_BUFFER | ERROR_BUFFER_OVERFLOW => {
                // Room for an adapter that joins between the two calls.
                size += 1024;
                bytes = vec![0; (size as usize).div_ceil(mem::size_of::<u64>())];
            }
            _ => return Err(io::Error::from_raw_os_error(result as i32)),
        }
    }
    Err(io::ErrorKind::ResourceBusy.into())
}

/// The addresses of this computer, each with the hardware address of the router in its network.
/// Windows remembers these routers. Nothing is sent to find them.
pub(super) fn routers() -> io::Result<Vec<(Ipv4Addr, [u8; 6])>> {
    let adapters = table(|bytes, size| unsafe { GetAdaptersInfo(bytes.cast(), size) })?;
    let neighbors = table(|bytes, size| unsafe { GetIpNetTable(bytes.cast(), size, 0) })?;
    let offset = mem::offset_of!(MIB_IPNETTABLE, table);
    let room = mem::size_of_val(neighbors.as_slice()).saturating_sub(offset);
    let rows = if room == 0 {
        &[]
    } else {
        // The table starts with its number of rows, which follow.
        unsafe {
            let count = neighbors.as_ptr().cast::<u32>().read() as usize;
            let count = count.min(room / mem::size_of::<MIB_IPNETROW_LH>());
            let first = neighbors.as_ptr().cast::<u8>().add(offset);
            slice::from_raw_parts(first.cast::<MIB_IPNETROW_LH>(), count)
        }
    };
    let mut found = Vec::new();
    for adapter in adapters_in(&adapters) {
        let router = addresses_in(&adapter.GatewayList).find_map(|gateway| {
            let row = rows.iter().find(|row| {
                row.dwIndex == adapter.Index
                    && Ipv4Addr::from(row.dwAddr.to_ne_bytes()) == gateway
                    && row.dwPhysAddrLen == 6
            })?;
            let hardware: [u8; 6] = row.bPhysAddr[..6].try_into().ok()?;
            (hardware != [0; 6]).then_some(hardware)
        });
        if let Some(router) = router {
            found.extend(addresses_in(&adapter.IpAddressList).map(|address| (address, router)));
        }
    }
    Ok(found)
}

/// The addresses of the adapter that Tailscale makes.
pub(super) fn tailscale() -> io::Result<Vec<Ipv4Addr>> {
    let adapters = table(|bytes, size| unsafe { GetAdaptersInfo(bytes.cast(), size) })?;
    let found = adapters_in(&adapters).filter(|adapter| {
        let name = adapter.Description.map(|letter| letter as u8);
        name.starts_with(b"Tailscale")
    });
    let found = found.flat_map(|adapter| addresses_in(&adapter.IpAddressList));
    Ok(found.collect())
}

/// The entries of the list point at each other inside `table`.
fn adapters_in(table: &[u64]) -> impl Iterator<Item = &IP_ADAPTER_INFO> {
    let first = (!table.is_empty()).then(|| table.as_ptr().cast::<IP_ADAPTER_INFO>());
    let first = first.and_then(|first| unsafe { first.as_ref() });
    std::iter::successors(first, |adapter| unsafe { adapter.Next.as_ref() })
}

/// The addresses of a list in an adapter, without the 0.0.0.0 that stands for none.
fn addresses_in(list: &IP_ADDR_STRING) -> impl Iterator<Item = Ipv4Addr> {
    let after = |entry: &&IP_ADDR_STRING| unsafe { entry.Next.as_ref() };
    std::iter::successors(Some(list), after).filter_map(|entry| {
        let text = entry.IpAddress.String.map(|letter| letter as u8);
        let text = std::str::from_utf8(text.split(|letter| *letter == 0).next()?).ok()?;
        let address = text.parse::<Ipv4Addr>().ok()?;
        (!address.is_unspecified()).then_some(address)
    })
}

pub(super) fn wsl_installed() -> bool {
    let mut key = null_mut();
    let path = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Lxss");
    // Only asks whether the key exists. No distribution is read or started.
    unsafe {
        let found = RegOpenKeyExW(HKEY_CURRENT_USER, path, 0, KEY_READ, &mut key) == ERROR_SUCCESS;
        if found {
            RegCloseKey(key);
        }
        found
    }
}
