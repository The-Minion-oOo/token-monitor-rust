//! The figures of macOS, from the kernel and the registry of its devices.

use super::{Amount, Counters, GpuWork, Io, Task};
use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr::{null, null_mut};

type Ref = *const c_void;
type Port = u32;

const UTF8: u32 = 0x0800_0100;
const DOUBLE: c_int = 13;
const VM_INFO: c_int = 4;
const CPU_LOAD_INFO: c_int = 3;

unsafe extern "C" {
    static mach_task_self_: Port;
    fn mach_host_self() -> Port;
    fn mach_port_deallocate(task: Port, name: Port) -> c_int;
    fn mach_timebase_info(info: *mut [u32; 2]) -> c_int;
    fn host_statistics64(host: Port, kind: c_int, info: *mut u32, count: *mut u32) -> c_int;
    fn proc_listallpids(buffer: *mut c_void, size: c_int) -> c_int;
    fn proc_pid_rusage(pid: c_int, kind: c_int, buffer: *mut u64) -> c_int;
    fn proc_name(pid: c_int, buffer: *mut c_void, size: u32) -> c_int;
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    fn IOServiceGetMatchingServices(port: Port, matching: *mut c_void, found: *mut Port) -> c_int;
    fn IOIteratorNext(iterator: Port) -> Port;
    fn IOObjectRelease(object: Port) -> c_int;
    fn IORegistryEntryCreateCFProperty(entry: Port, key: Ref, allocator: Ref, options: u32) -> Ref;
    fn IORegistryEntryGetChildIterator(
        entry: Port,
        plane: *const c_char,
        children: *mut Port,
    ) -> c_int;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(object: Ref);
    fn CFStringCreateWithCString(allocator: Ref, text: *const c_char, encoding: u32) -> Ref;
    fn CFStringGetCString(text: Ref, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFDictionaryGetValue(dictionary: Ref, key: Ref) -> Ref;
    fn CFGetTypeID(object: Ref) -> usize;
    fn CFDictionaryGetTypeID() -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFArrayGetTypeID() -> usize;
    fn CFNumberGetValue(number: Ref, kind: c_int, value: *mut c_void) -> u8;
    fn CFArrayGetCount(array: Ref) -> isize;
    fn CFArrayGetValueAtIndex(array: Ref, index: isize) -> Ref;
}

/// Something that is given back when this goes.
struct Owned(Ref);

impl Owned {
    fn new(object: Ref) -> Option<Self> {
        // Only what is there may be given back. macOS ends the app otherwise.
        (!object.is_null()).then(|| Self(object))
    }

    fn text(text: &CStr) -> Option<Self> {
        // SAFETY: The text ends with a zero.
        Self::new(unsafe { CFStringCreateWithCString(null(), text.as_ptr(), UTF8) })
    }

    fn is(&self, kind: unsafe extern "C" fn() -> usize) -> bool {
        // SAFETY: The object is alive.
        unsafe { CFGetTypeID(self.0) == kind() }
    }

    /// The figure under `key`, when this is a dictionary.
    fn figure(&self, key: &Self) -> Option<f64> {
        if !self.is(CFDictionaryGetTypeID) {
            return None;
        }
        // SAFETY: Both are alive, and this is a dictionary.
        figure(unsafe { CFDictionaryGetValue(self.0, key.0) })
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: It was given to this one, which gives it back once.
        unsafe { CFRelease(self.0) };
    }
}

fn figure(value: Ref) -> Option<f64> {
    let mut figure = 0.0_f64;
    // SAFETY: The value belongs to an object that is alive, and is a number when it is read.
    unsafe {
        if value.is_null() || CFGetTypeID(value) != CFNumberGetTypeID() {
            return None;
        }
        (CFNumberGetValue(value, DOUBLE, (&raw mut figure).cast()) != 0).then_some(figure)
    }
}

/// An entry of the registry, or a walk over several.
struct Entry(Port);

impl Drop for Entry {
    fn drop(&mut self) {
        // SAFETY: As for `Owned`.
        unsafe { IOObjectRelease(self.0) };
    }
}

impl Entry {
    fn all(kind: &CStr) -> Option<Self> {
        let mut found = 0;
        // SAFETY: The walk takes over the description of what to find.
        unsafe {
            let matching = IOServiceMatching(kind.as_ptr());
            if matching.is_null() || IOServiceGetMatchingServices(0, matching, &mut found) != 0 {
                return None;
            }
        }
        Some(Self(found))
    }

    fn children(&self) -> Option<Self> {
        let mut found = 0;
        // SAFETY: This is an entry of the registry.
        let failed =
            unsafe { IORegistryEntryGetChildIterator(self.0, c"IOService".as_ptr(), &mut found) };
        (failed == 0).then(|| Self(found))
    }

    /// The next entry of a walk.
    fn next(&self) -> Option<Self> {
        // SAFETY: This is a walk.
        let next = unsafe { IOIteratorNext(self.0) };
        (next != 0).then(|| Self(next))
    }

    fn property(&self, key: &Owned) -> Option<Owned> {
        // SAFETY: Both are alive.
        Owned::new(unsafe { IORegistryEntryCreateCFProperty(self.0, key.0, null(), 0) })
    }
}

/// The figures of all devices of a kind, or of the first one that has them all.
fn figures<const N: usize>(
    kind: &CStr,
    group: &CStr,
    names: [&CStr; N],
    first: bool,
) -> Option<[f64; N]> {
    let group = Owned::text(group)?;
    let names: Vec<_> = names.into_iter().filter_map(Owned::text).collect();
    let all = Entry::all(kind)?;
    let mut sums = None;
    while let Some(entry) = all.next() {
        let Some(data) = entry.property(&group) else {
            continue;
        };
        let row: Option<Vec<f64>> = names.iter().map(|name| data.figure(name)).collect();
        let Some(row) = row.filter(|row| row.len() == N) else {
            continue;
        };
        let sums = sums.get_or_insert([0.0; N]);
        for (sum, value) in sums.iter_mut().zip(row) {
            *sum += value;
        }
        if first {
            break;
        }
    }
    sums
}

pub(super) fn memory() -> f64 {
    let mut bytes = 0_u64;
    let mut size = size_of::<u64>();
    // SAFETY: The size says how much room there is.
    unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&raw mut bytes).cast(),
            &mut size,
            null_mut(),
            0,
        );
    }
    bytes as f64
}

pub(super) struct Source {
    host: Port,
    /// The milliseconds in a tick of the kernel's clock.
    tick: f64,
    links: Vec<u8>,
}

impl Drop for Source {
    fn drop(&mut self) {
        // SAFETY: The right to this port was given in `new`.
        unsafe { mach_port_deallocate(mach_task_self_, self.host) };
    }
}

impl Source {
    pub(super) fn new() -> Self {
        let mut base = [1; 2];
        // SAFETY: Both only answer.
        let host = unsafe {
            mach_timebase_info(&mut base);
            mach_host_self()
        };
        Self {
            host,
            tick: f64::from(base[0]) / f64::from(base[1]) / 1e6,
            links: vec![0; 65536],
        }
    }

    fn statistics<const N: usize>(&self, kind: c_int) -> Option<([u32; N], usize)> {
        let mut info = [0; N];
        let mut count = N as u32;
        // SAFETY: The count says how much room there is.
        let failed = unsafe { host_statistics64(self.host, kind, info.as_mut_ptr(), &mut count) };
        (failed == 0).then_some((info, count as usize))
    }

    pub(super) fn counters(&mut self) -> Counters {
        // SAFETY: It only answers.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as f64;
        // What programs use, what can't be moved and what is compressed, as in Activity Monitor.
        let ram = self.statistics::<104>(VM_INFO).filter(|(_, n)| *n >= 36);
        let ram = ram.map(|(info, _)| {
            let pages = |at: usize| f64::from(info[at]);
            (pages(3) + pages(32) + pages(35) - pages(22)) * page
        });
        let ticks = self.statistics::<4>(CPU_LOAD_INFO).filter(|(_, n)| *n == 4);
        let ticks = ticks.map(|(info, _)| {
            let [user, system, idle, nice] = info.map(f64::from);
            [user + system + nice, idle]
        });
        let network = self.network();
        Counters {
            ticks,
            ram,
            received: network.map(|[received, _]| Amount::Total(received)),
            sent: network.map(|[_, sent]| Amount::Total(sent)),
        }
    }

    fn network(&mut self) -> Option<[f64; 2]> {
        // The list of the links with their counters of 64 bits.
        let mut path = [4, 17, 0, 0, 6, 0];
        let mut size = self.links.len();
        // SAFETY: The size says how much room there is.
        let failed = unsafe {
            let room = self.links.as_mut_ptr().cast();
            libc::sysctl(path.as_mut_ptr(), 6, room, &mut size, null_mut(), 0)
        };
        if failed != 0 {
            let more = (self.links.len() * 2).min(1 << 20);
            self.links.resize(more, 0);
            return None;
        }
        Some(links(&self.links[..size.min(self.links.len())]))
    }

    pub(super) fn io(&mut self) -> Io {
        let gpu = figures(
            c"IOAccelerator",
            c"PerformanceStatistics",
            [c"Device Utilization %"],
            true,
        );
        let disks = figures(
            c"IOBlockStorageDriver",
            c"Statistics",
            [c"Bytes (Read)", c"Bytes (Write)"],
            false,
        );
        Io {
            gpu: gpu.map(|[busy]| busy.clamp(0.0, 100.0)),
            gpus: Vec::new(),
            read: disks.map(|[read, _]| Amount::Total(read)),
            written: disks.map(|[_, written]| Amount::Total(written)),
        }
    }

    pub(super) fn processes(&mut self) -> Vec<Task> {
        // Without a single one, the registry doesn't tell.
        let gpu = graphics().unwrap_or_default();
        // SAFETY: The first call only asks how many there are. The size of the room is given.
        let ids = unsafe {
            let count = proc_listallpids(null_mut(), 0).max(0) as usize + 256;
            let mut ids = vec![0_i32; count];
            let count = proc_listallpids(ids.as_mut_ptr().cast(), (count * 4) as c_int);
            ids.truncate(count.max(0) as usize);
            ids
        };
        let tasks = ids.into_iter().filter(|&pid| pid > 0).filter_map(|pid| {
            let mut usage = [0_u64; 20];
            let mut name = [0_u8; 256];
            // SAFETY: The second kind of figures has 19 places, and the name's room is given.
            let length = unsafe {
                if proc_pid_rusage(pid, 2, usage.as_mut_ptr()) != 0 {
                    return None;
                }
                proc_name(pid, name.as_mut_ptr().cast(), name.len() as u32)
            };
            let name = &name[..(length.max(0) as usize).min(name.len())];
            let time = gpu.get(&(pid as u32)).copied().unwrap_or_default();
            Some(Task {
                pid: pid as u32,
                parent: 0,
                name: String::from_utf8_lossy(name).into_owned(),
                start: usage[10],
                cpu: (usage[2] + usage[3]) as f64 * self.tick,
                ram: Some(usage[9] as f64),
                gpu: (!gpu.is_empty()).then_some(GpuWork::Time(time)),
                read: Some(usage[18] as f64),
                written: Some(usage[19] as f64),
            })
        });
        tasks.collect()
    }

    pub(super) fn forget_processes(&mut self) {}
}

/// The bytes received and sent over the links that are devices.
fn links(list: &[u8]) -> [f64; 2] {
    let mut sums = [0.0; 2];
    let mut at = 0;
    while let Some(head) = list.get(at..at + 4) {
        let length = usize::from(u16::from_le_bytes([head[0], head[1]]));
        let Some(link) = list.get(at..at + length).filter(|_| length > 0) else {
            break;
        };
        const LINK: u8 = 18;
        if head[3] == LINK && length >= 170 && link[165] >= 2 && &link[168..170] == b"en" {
            for (sum, place) in sums.iter_mut().zip([96, 104]) {
                let bytes = link[place..place + 8].try_into().expect("eight bytes");
                *sum += u64::from_le_bytes(bytes) as f64;
            }
        }
        at += length;
    }
    sums
}

/// The time each process kept the graphics card busy, as Activity Monitor reads it.
fn graphics() -> Option<HashMap<u32, f64>> {
    let [creator, usage, time] =
        [c"IOUserClientCreator", c"AppUsage", c"accumulatedGPUTime"].map(Owned::text);
    let (creator, usage, time) = (creator?, usage?, time?);
    let mut times = HashMap::new();
    let all = Entry::all(c"IOAccelerator")?;
    while let Some(accelerator) = all.next() {
        let Some(clients) = accelerator.children() else {
            continue;
        };
        while let Some(client) = clients.next() {
            let pid = client.property(&creator).and_then(|name| pid(&name));
            let Some(pid) = pid else {
                continue;
            };
            let queues = client.property(&usage);
            let Some(queues) = queues.filter(|queues| queues.is(CFArrayGetTypeID)) else {
                continue;
            };
            // SAFETY: It is an array, and its parts live as long as it does.
            unsafe {
                for index in 0..CFArrayGetCount(queues.0) {
                    let queue = CFArrayGetValueAtIndex(queues.0, index);
                    if queue.is_null() || CFGetTypeID(queue) != CFDictionaryGetTypeID() {
                        continue;
                    }
                    if let Some(worked) = figure(CFDictionaryGetValue(queue, time.0)) {
                        *times.entry(pid).or_default() += worked;
                    }
                }
            }
        }
    }
    Some(times)
}

/// The process in a name such as `pid 123, Safari`.
fn pid(name: &Owned) -> Option<u32> {
    if !name.is(CFStringGetTypeID) {
        return None;
    }
    let mut text = [0_u8; 64];
    // SAFETY: It is a text, and the size of the room is given.
    unsafe {
        let room = text.as_mut_ptr().cast();
        if CFStringGetCString(name.0, room, text.len() as isize, UTF8) == 0 {
            return None;
        }
    }
    let text = CStr::from_bytes_until_nul(&text).ok()?.to_str().ok()?;
    text.strip_prefix("pid ")?.split_once(',')?.0.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_figure_that_is_missing_is_nothing_to_give_back() {
        assert!(Owned::new(null()).is_none());
        assert!(Entry(0).next().is_none());
        let key = Owned::text(c"No device has this").unwrap();
        let all = Entry::all(c"IOService").unwrap();
        assert!(all.next().unwrap().property(&key).is_none());
    }
}
