//! Apps, sensors and hardware on macOS. Temperatures, power and clocks come from interfaces that
//! Apple doesn't describe, so each of them may be missing. Only Apple's own processors have them.

use super::{Cores, Device, Sensors};
use crate::system_monitor::Process;
use crate::windows::service_icon;
use eframe::egui::ColorImage;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::fs;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::time::Instant;

type Ref = *const c_void;
type Port = u32;

const UTF8: u32 = 0x0800_0100;
const NUMBER_32: c_int = 3;

unsafe extern "C" {
    static mach_task_self_: Port;
    fn proc_pidpath(pid: c_int, buffer: *mut c_void, size: u32) -> c_int;
    fn proc_pid_rusage(pid: c_int, kind: c_int, buffer: *mut u64) -> c_int;
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    fn IOServiceGetMatchingService(port: Port, matching: *mut c_void) -> Port;
    fn IOServiceOpen(service: Port, task: Port, kind: u32, connection: *mut Port) -> c_int;
    fn IOServiceClose(connection: Port) -> c_int;
    fn IOObjectRelease(object: Port) -> c_int;
    fn IOConnectCallStructMethod(
        connection: Port,
        method: u32,
        input: *const c_void,
        input_size: usize,
        output: *mut c_void,
        output_size: *mut usize,
    ) -> c_int;
    fn IORegistryEntryFromPath(port: Port, path: *const c_char) -> Port;
    fn IORegistryEntryCreateCFProperty(entry: Port, key: Ref, allocator: Ref, options: u32) -> Ref;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(object: Ref);
    fn CFGetTypeID(object: Ref) -> usize;
    fn CFStringCreateWithCString(allocator: Ref, text: *const c_char, encoding: u32) -> Ref;
    fn CFStringGetCString(text: Ref, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFDictionaryGetValue(dictionary: Ref, key: Ref) -> Ref;
    fn CFDictionaryCreateMutableCopy(allocator: Ref, capacity: isize, from: Ref) -> Ref;
    fn CFArrayGetCount(array: Ref) -> isize;
    fn CFArrayGetValueAtIndex(array: Ref, index: isize) -> Ref;
    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(number: Ref, kind: c_int, value: *mut c_void) -> u8;
    fn CFDataGetTypeID() -> usize;
    fn CFDataGetLength(data: Ref) -> isize;
    fn CFDataGetBytePtr(data: Ref) -> *const u8;
}

/// The functions of `libIOReport`, which is looked for only here.
struct Report {
    _library: libloading::Library,
    channels: unsafe extern "C" fn(Ref, Ref, u64, u64, u64) -> Ref,
    subscribe: unsafe extern "C" fn(Ref, Ref, *mut Ref, u64, Ref) -> Ref,
    samples: unsafe extern "C" fn(Ref, Ref, Ref) -> Ref,
    delta: unsafe extern "C" fn(Ref, Ref, Ref) -> Ref,
    name: unsafe extern "C" fn(Ref) -> Ref,
    unit: unsafe extern "C" fn(Ref) -> Ref,
    integer: unsafe extern "C" fn(Ref, c_int) -> i64,
    states: unsafe extern "C" fn(Ref) -> c_int,
    state_name: unsafe extern "C" fn(Ref, c_int) -> Ref,
    residency: unsafe extern "C" fn(Ref, c_int) -> i64,
}

impl Report {
    fn new() -> Option<Self> {
        // SAFETY: The types are those these functions are known to have.
        unsafe {
            let library = libloading::Library::new("/usr/lib/libIOReport.dylib").ok()?;
            macro_rules! function {
                ($name:literal) => {
                    *library.get($name).ok()?
                };
            }
            Some(Self {
                channels: function!(b"IOReportCopyChannelsInGroup\0"),
                subscribe: function!(b"IOReportCreateSubscription\0"),
                samples: function!(b"IOReportCreateSamples\0"),
                delta: function!(b"IOReportCreateSamplesDelta\0"),
                name: function!(b"IOReportChannelGetChannelName\0"),
                unit: function!(b"IOReportChannelGetUnitLabel\0"),
                integer: function!(b"IOReportSimpleGetIntegerValue\0"),
                states: function!(b"IOReportStateGetCount\0"),
                state_name: function!(b"IOReportStateGetNameForIndex\0"),
                residency: function!(b"IOReportStateGetResidency\0"),
                _library: library,
            })
        }
    }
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
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: It was given to this one, which gives it back once.
        unsafe { CFRelease(self.0) };
    }
}

/// # Safety
///
/// It has to be a text or nothing.
unsafe fn read(text: Ref) -> String {
    let mut room = [0_u8; 128];
    if text.is_null() {
        return String::new();
    }
    // SAFETY: The size of the room is given.
    unsafe { CFStringGetCString(text, room.as_mut_ptr().cast(), room.len() as isize, UTF8) };
    let text = CStr::from_bytes_until_nul(&room);
    text.map_or_else(
        |_| String::new(),
        |text| text.to_string_lossy().into_owned(),
    )
}

fn setting<T: Default>(name: &CStr) -> Option<T> {
    let mut value = T::default();
    let mut size = size_of::<T>();
    // SAFETY: The size says how much room there is.
    let failed = unsafe {
        let room = (&raw mut value).cast();
        libc::sysctlbyname(name.as_ptr(), room, &mut size, null_mut(), 0)
    };
    (failed == 0 && size == size_of::<T>()).then_some(value)
}

fn setting_text(name: &CStr) -> Option<String> {
    let mut room = [0_u8; 256];
    let mut size = room.len();
    // SAFETY: As above.
    let failed = unsafe {
        let start = room.as_mut_ptr().cast();
        libc::sysctlbyname(name.as_ptr(), start, &mut size, null_mut(), 0)
    };
    let text = CStr::from_bytes_until_nul(&room).ok()?;
    let text = text.to_string_lossy().trim().to_owned();
    (failed == 0 && !text.is_empty()).then_some(text)
}

pub(super) struct Apps;

/// The app a process belongs to. Its helpers lie in the folder of the app itself.
pub(super) fn bundle(process: &Process) -> Option<String> {
    let mut path = vec![0_u8; 4096];
    // SAFETY: The size of the room is given.
    let length = unsafe {
        let room = path.as_mut_ptr().cast();
        proc_pidpath(process.pid as c_int, room, path.len() as u32)
    };
    let path = std::str::from_utf8(path.get(..usize::try_from(length).ok()?)?).ok()?;
    let app = outer_app(path)?;
    let mut usage = [0_u64; 20];
    // SAFETY: The second kind of figures has 19 places. This asks again who has the number now.
    let failed = unsafe { proc_pid_rusage(process.pid as c_int, 2, usage.as_mut_ptr()) };
    (failed == 0 && usage[10] == process.start).then(|| app.to_owned())
}

fn outer_app(path: &str) -> Option<&str> {
    let lower = path.to_ascii_lowercase();
    let end = lower.find(".app/")? + 4;
    path.starts_with('/').then(|| &path[..end])
}

impl Apps {
    pub(super) fn new() -> Self {
        Self
    }

    pub(super) fn name(&mut self, _: &Process) -> Option<String> {
        None
    }

    pub(super) fn icon_key(&mut self, process: &Process) -> Option<String> {
        bundle(process)
    }

    /// The icon in the folder of an app: the one with its name, or else the first.
    pub(super) fn icon(&self, app: &str) -> Option<ColorImage> {
        let folder = Path::new(app).join("Contents/Resources");
        let mut files: Vec<_> = fs::read_dir(folder)
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|kind| kind == "icns"))
            .collect();
        let name = Path::new(app).file_stem()?.to_str()?.to_lowercase();
        files.sort_by_key(|path| {
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            let stem = stem.to_lowercase();
            let rank = match stem.as_str() {
                "appicon" => 0,
                stem if stem == name => 1,
                "app" | "icon" | "electron" => 2,
                _ => 3,
            };
            (rank, stem)
        });
        let file = files.first()?;
        if fs::metadata(file).ok()?.len() > 16 << 20 {
            return None;
        }
        service_icon::png_image(service_icon::icns_picture(&fs::read(file).ok()?)?)
    }
}

/// Channels of one kind, and the figures of the last time.
struct Subscription {
    subscription: Owned,
    channels: Owned,
    before: Option<(Owned, Instant)>,
}

impl Subscription {
    fn new(report: &Report, group: &CStr, part: Option<&CStr>) -> Option<Self> {
        let group = Owned::text(group)?;
        let part = part.and_then(Owned::text);
        // SAFETY: What is made here is given back, and the rest lives long enough.
        unsafe {
            let part = part.as_ref().map_or(null(), |part| part.0);
            let found = Owned::new((report.channels)(group.0, part, 0, 0, 0))?;
            let copy = Owned::new(CFDictionaryCreateMutableCopy(null(), 0, found.0))?;
            let mut channels = null();
            let subscription = (report.subscribe)(null(), copy.0, &mut channels, 0, null());
            Some(Self {
                subscription: Owned::new(subscription)?,
                channels: Owned::new(channels)?,
                before: None,
            })
        }
    }

    /// Hands over each channel with what it counted since the last time, and the seconds.
    fn sample(&mut self, report: &Report, mut take: impl FnMut(Ref, f64)) {
        // SAFETY: The channels belong to the difference, which lives until the end.
        unsafe {
            let samples = (report.samples)(self.subscription.0, self.channels.0, null());
            let Some(now) = Owned::new(samples) else {
                return;
            };
            let at = Instant::now();
            if let Some((before, since)) = &self.before {
                let seconds = at.duration_since(*since).as_secs_f64();
                let delta = Owned::new((report.delta)(before.0, now.0, null()));
                let key = Owned::text(c"IOReportChannels");
                if let (Some(delta), Some(key), true) = (delta, key, (0.1..10.0).contains(&seconds))
                {
                    let list = CFDictionaryGetValue(delta.0, key.0);
                    let count = if list.is_null() {
                        0
                    } else {
                        CFArrayGetCount(list)
                    };
                    for index in 0..count {
                        take(CFArrayGetValueAtIndex(list, index), seconds);
                    }
                }
            }
            self.before = Some((now, at));
        }
    }
}

/// The question to the chip with the temperatures and its answer have the same form.
const SMC_SIZE: usize = 80;

struct Smc(Port);

impl Drop for Smc {
    fn drop(&mut self) {
        // SAFETY: It was opened by this one.
        unsafe { IOServiceClose(self.0) };
    }
}

impl Smc {
    fn open() -> Option<Self> {
        let mut connection = 0;
        // SAFETY: The service is given back.
        unsafe {
            let service = IOServiceGetMatchingService(0, IOServiceMatching(c"AppleSMC".as_ptr()));
            if service == 0 {
                return None;
            }
            let failed = IOServiceOpen(service, mach_task_self_, 0, &mut connection);
            IOObjectRelease(service);
            (failed == 0).then(|| Self(connection))
        }
    }

    fn ask(&self, command: u8, key: u32, size: u32, index: u32) -> Option<[u8; SMC_SIZE]> {
        let mut question = [0_u8; SMC_SIZE];
        question[0..4].copy_from_slice(&key.to_le_bytes());
        question[28..32].copy_from_slice(&size.to_le_bytes());
        question[42] = command;
        question[44..48].copy_from_slice(&index.to_le_bytes());
        let mut answer = [0_u8; SMC_SIZE];
        let mut length = SMC_SIZE;
        // SAFETY: Both have the size that is given.
        let failed = unsafe {
            let (question, answer) = (question.as_ptr().cast(), answer.as_mut_ptr().cast());
            IOConnectCallStructMethod(self.0, 2, question, SMC_SIZE, answer, &mut length)
        };
        (failed == 0 && length == SMC_SIZE && answer[40] == 0).then_some(answer)
    }

    /// The keys of the temperatures of the cores and of the graphics.
    fn temperature_keys(&self) -> Option<Vec<u32>> {
        const FLOAT: u32 = u32::from_be_bytes(*b"flt ");
        let word = |answer: &[u8; SMC_SIZE], at: usize| {
            u32::from_le_bytes(answer[at..at + 4].try_into().expect("four bytes"))
        };
        let count = self.ask(5, u32::from_be_bytes(*b"#KEY"), 4, 0)?;
        let count = u32::from_be_bytes(count[48..52].try_into().expect("four bytes"));
        let mut keys = Vec::new();
        for index in 0..count.min(16_384) {
            if keys.len() == 256 {
                break;
            }
            let Some(answer) = self.ask(8, 0, 0, index) else {
                continue;
            };
            let key = word(&answer, 0);
            let name = key.to_be_bytes();
            if !(name.starts_with(b"Tp0") || name.starts_with(b"Te0") || name.starts_with(b"Tg")) {
                continue;
            }
            let float = self.ask(9, key, 0, 0);
            if float.is_some_and(|about| word(&about, 32) == FLOAT && word(&about, 28) == 4) {
                keys.push(key);
            }
        }
        Some(keys)
    }
}

pub(super) struct SensorReader {
    report: Option<Report>,
    cores: Cores,
    keys: Option<Vec<u32>>,
    energy: Option<Subscription>,
    clocks: Option<(Subscription, [Vec<u32>; 2])>,
}

impl SensorReader {
    pub(super) fn new() -> Self {
        let report = cfg!(target_arch = "aarch64").then(Report::new).flatten();
        let count = |name: &CStr| setting::<i32>(name).unwrap_or(0).max(0) as u32;
        let energy = report
            .as_ref()
            .and_then(|report| Subscription::new(report, c"Energy Model", None));
        let clocks = report.as_ref().and_then(|report| {
            let tables = clock_tables()?;
            let part = Some(c"CPU Core Performance States");
            Some((Subscription::new(report, c"CPU Stats", part)?, tables))
        });
        Self {
            report,
            cores: Cores {
                fast: count(c"hw.perflevel0.physicalcpu"),
                efficient: count(c"hw.perflevel1.physicalcpu"),
                gpu: graphics_cores().unwrap_or(0),
                gigahertz: None,
            },
            keys: None,
            energy,
            clocks,
        }
    }

    pub(super) fn read(&mut self) -> Option<Sensors> {
        let report = self.report.as_ref()?;
        let mut sensors = Sensors::default();
        if let Some(smc) = Smc::open() {
            if self.keys.is_none() {
                self.keys = smc.temperature_keys();
            }
            let mut sums = [(0.0, 0); 2];
            for &key in self.keys.iter().flatten() {
                let Some(answer) = smc.ask(5, key, 4, 0) else {
                    continue;
                };
                let celsius = f32::from_le_bytes(answer[48..52].try_into().expect("four bytes"));
                if celsius > 10.0 && celsius < 130.0 {
                    let graphics = key.to_be_bytes().starts_with(b"Tg");
                    let sum = &mut sums[usize::from(graphics)];
                    *sum = (sum.0 + f64::from(celsius), sum.1 + 1);
                }
            }
            let [cpu, gpu] = sums.map(|(sum, count)| (count > 0).then(|| sum / f64::from(count)));
            (sensors.cpu_celsius, sensors.gpu_celsius) = (cpu, gpu);
        }
        if let Some(energy) = &mut self.energy {
            energy.sample(report, |channel, seconds| {
                // SAFETY: The channel lives during this call.
                let (name, unit, amount) = unsafe {
                    (
                        read((report.name)(channel)),
                        read((report.unit)(channel)),
                        (report.integer)(channel, 0),
                    )
                };
                let scale = match unit.as_str() {
                    "mJ" => 1e-3,
                    "uJ" => 1e-6,
                    "nJ" => 1e-9,
                    _ => return,
                };
                let watts = amount as f64 * scale / seconds;
                match name.as_str() {
                    "CPU Energy" if watts > 0.0 => sensors.cpu_watts = Some(watts),
                    "GPU Energy" if watts >= 0.0 => sensors.gpu_watts = Some(watts),
                    _ => (),
                }
            });
        }
        let mut cores = self.cores;
        if let Some((clocks, tables)) = &mut self.clocks {
            let mut sums = [[0.0; 2]; 2];
            clocks.sample(report, |channel, _| {
                // SAFETY: As above.
                let name = unsafe { read((report.name)(channel)) };
                let group = match name {
                    name if name.starts_with("PCPU") => 0,
                    name if name.starts_with("ECPU") => 1,
                    _ => return,
                };
                if let Some([sum, time]) = clock(report, channel, &tables[group]) {
                    sums[group][0] += sum;
                    sums[group][1] += time;
                }
            });
            // The table counts in thousands.
            let [fast, efficient] = sums.map(|[sum, time]| sum / time / 1e6);
            let known = fast.is_finite() && efficient.is_finite();
            cores.gigahertz = known.then_some([fast, efficient]);
        }
        sensors.cores = Some(cores);
        Some(sensors)
    }
}

/// The clock of one core, weighed by the time in each state, and that time.
fn clock(report: &Report, channel: Ref, table: &[u32]) -> Option<[f64; 2]> {
    // SAFETY: The channel lives during this call, and the states are within its count.
    unsafe {
        let count = (report.states)(channel) - 1;
        if !(1..=64).contains(&count) || table.len() != 2 * count as usize {
            return None;
        }
        let mut sums = [0.0; 2];
        for state in 0..count {
            // Rest comes first and has no clock.
            let name = read((report.state_name)(channel, state + 1));
            if !name.starts_with(&format!("V{state}P")) {
                return None;
            }
            let time = (report.residency)(channel, state + 1).max(0) as f64;
            sums[0] += time * f64::from(table[2 * state as usize]);
            sums[1] += time;
        }
        (sums[1] > 0.0).then_some(sums)
    }
}

/// The clocks of the states, which are only known to be right for one processor.
fn clock_tables() -> Option<[Vec<u32>; 2]> {
    if setting_text(c"machdep.cpu.brand_string").as_deref() != Some("Apple M5") {
        return None;
    }
    // SAFETY: The entry and what it holds are given back, and the bytes are within their count.
    unsafe {
        let entry = IORegistryEntryFromPath(0, c"IODeviceTree:/arm-io/pmgr".as_ptr());
        if entry == 0 {
            return None;
        }
        let table = |name: &CStr| {
            let key = Owned::text(name)?;
            let data = Owned::new(IORegistryEntryCreateCFProperty(entry, key.0, null(), 0))?;
            if CFGetTypeID(data.0) != CFDataGetTypeID() {
                return None;
            }
            let length = CFDataGetLength(data.0).max(0) as usize;
            let bytes = std::slice::from_raw_parts(CFDataGetBytePtr(data.0), length);
            let words = bytes.as_chunks::<4>().0.iter();
            Some(words.map(|word| u32::from_le_bytes(*word)).collect())
        };
        let tables = (
            table(c"voltage-states5-sram"),
            table(c"voltage-states1-sram"),
        );
        IOObjectRelease(entry);
        Some([tables.0?, tables.1?])
    }
}

fn graphics_cores() -> Option<u32> {
    let key = Owned::text(c"gpu-core-count")?;
    let mut cores = 0_i32;
    // SAFETY: The service is given back, and the value is a number when it is read.
    unsafe {
        let service = IOServiceGetMatchingService(0, IOServiceMatching(c"IOAccelerator".as_ptr()));
        if service == 0 {
            return None;
        }
        let value = IORegistryEntryCreateCFProperty(service, key.0, null(), 0);
        IOObjectRelease(service);
        let value = Owned::new(value)?;
        if CFGetTypeID(value.0) != CFNumberGetTypeID() {
            return None;
        }
        CFNumberGetValue(value.0, NUMBER_32, (&raw mut cores).cast());
    }
    u32::try_from(cores).ok()
}

pub(super) fn device() -> Device {
    let processor = setting_text(c"machdep.cpu.brand_string").unwrap_or_default();
    let mut started = libc::timeval {
        tv_sec: 0,
        tv_usec: 0,
    };
    let mut size = size_of::<libc::timeval>();
    // SAFETY: The size says how much room there is.
    let failed = unsafe {
        let room = (&raw mut started).cast();
        libc::sysctlbyname(c"kern.boottime".as_ptr(), room, &mut size, null_mut(), 0)
    };
    let now = chrono::Utc::now().timestamp();
    let home = std::env::home_dir().unwrap_or_default();
    let storage = rustix::fs::statvfs(&home).ok().map(|disk| {
        let block = disk.f_frsize as f64;
        [disk.f_blocks as f64 * block, disk.f_bavail as f64 * block]
    });
    Device {
        model: setting_text(c"hw.model"),
        system: crate::this_system::release().0,
        build: setting_text(c"kern.osversion"),
        // The graphics of these processors have the name of the whole.
        gpu: processor.starts_with("Apple").then(|| processor.clone()),
        processor,
        uptime: if failed == 0 {
            (now - started.tv_sec).max(0) as f64
        } else {
            0.0
        },
        storage: storage.filter(|[total, _]| *total > 0.0),
        ..Device::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_helper_belongs_to_the_outer_app() {
        let path = "/Applications/A.app/Contents/Frameworks/B.app/Contents/MacOS/B";
        assert_eq!(outer_app(path), Some("/Applications/A.app"));
        assert_eq!(outer_app("/usr/bin/ssh"), None);
        assert_eq!(outer_app("/Users/a/b.apple/c"), None);
    }

    /// The readings may be missing, but asking for them twice must not fail.
    #[test]
    fn the_sensors_can_be_read_again() {
        let mut reader = SensorReader::new();
        for _ in 0..2 {
            let sensors = reader.read().unwrap_or_default();
            for celsius in [sensors.cpu_celsius, sensors.gpu_celsius]
                .into_iter()
                .flatten()
            {
                assert!((10.0..130.0).contains(&celsius));
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
    }
}
