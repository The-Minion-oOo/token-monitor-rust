//! The figures of Windows, as the Task Manager has them.

use super::{Amount, Counters, Gpu, GpuWork, Io, Task};
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use windows_sys::Wdk::System::SystemInformation::{
    NtQuerySystemInformation, SystemProcessInformation,
};
use windows_sys::Win32::Foundation::{FILETIME, STATUS_INFO_LENGTH_MISMATCH};
use windows_sys::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PdhAddEnglishCounterW,
    PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::GetSystemTimes;
use windows_sys::core::PCWSTR;
use windows_sys::w;

/// A share may be more than 100 percent.
const NO_LIMIT: u32 = 0x8000;
/// More instances than any computer has.
const MOST_BYTES: u32 = 16 << 20;

/// Counters that are read together. The system works out what they are by the second.
pub(crate) struct Query<const N: usize> {
    query: PDH_HQUERY,
    counters: [PDH_HCOUNTER; N],
    room: Vec<u64>,
}

impl<const N: usize> Query<N> {
    pub(crate) fn new(paths: [PCWSTR; N]) -> Option<Self> {
        let mut query = null_mut();
        // SAFETY: The paths end with a zero. A counter this computer lacks stays empty.
        unsafe {
            if PdhOpenQueryW(null(), 0, &mut query) != 0 {
                return None;
            }
            let counters = paths.map(|path| {
                let mut counter = null_mut();
                let missing = PdhAddEnglishCounterW(query, path, 0, &mut counter) != 0;
                if missing { null_mut() } else { counter }
            });
            Some(Self {
                query,
                counters,
                room: Vec::new(),
            })
        }
    }

    /// Reads all of them and hands each instance to `take`, with the number of its counter.
    pub(crate) fn sample(&mut self, mut take: impl FnMut(usize, &[u16], f64)) {
        // SAFETY: The query is open.
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return;
        }
        for (index, counter) in self.counters.into_iter().enumerate() {
            if counter.is_null() {
                continue;
            }
            let (mut bytes, mut count) = (0, 0);
            let format = PDH_FMT_DOUBLE | NO_LIMIT;
            // SAFETY: The first call only asks for the size. The room is aligned for the items,
            // whose names lie in it too.
            unsafe {
                PdhGetFormattedCounterArrayW(counter, format, &mut bytes, &mut count, null_mut());
                if bytes == 0 || bytes > MOST_BYTES {
                    continue;
                }
                self.room.resize((bytes as usize).div_ceil(8), 0);
                let items = self.room.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
                if PdhGetFormattedCounterArrayW(counter, format, &mut bytes, &mut count, items) != 0
                {
                    continue;
                }
                for item in std::slice::from_raw_parts(items, count as usize) {
                    let value = item.FmtValue.Anonymous.doubleValue;
                    if item.FmtValue.CStatus <= 1 && value.is_finite() {
                        let length = (0..).take_while(|&at| *item.szName.add(at) != 0).count();
                        take(
                            index,
                            std::slice::from_raw_parts(item.szName, length),
                            value,
                        );
                    }
                }
            }
        }
    }
}

impl<const N: usize> Drop for Query<N> {
    fn drop(&mut self) {
        // SAFETY: It is open, and closed once.
        unsafe { PdhCloseQuery(self.query) };
    }
}

pub(super) fn memory() -> f64 {
    status().map_or(0.0, |status| status.ullTotalPhys as f64)
}

fn status() -> Option<MEMORYSTATUSEX> {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: The length says how large it is.
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some(status)
}

pub(super) struct Source {
    network: Option<Query<2>>,
    io: Option<Query<5>>,
    /// The share of the busiest engine for each process, once any is known.
    gpu: HashMap<u32, f64>,
    list: Vec<u64>,
}

/// The parts of `pid_4_luid_0x0_0xD1E8_phys_0_eng_0_engtype_3D`: the process, the adapter and
/// everything after the process, which names the engine.
fn engine(name: &str) -> Option<(Option<u32>, String, &str)> {
    let (pid, engine) = match name.strip_prefix("pid_") {
        Some(rest) => {
            let (pid, engine) = rest.split_once('_')?;
            (pid.parse().ok(), engine)
        }
        None => (None, name),
    };
    let mut parts = engine.strip_prefix("luid_")?.splitn(3, '_');
    let id = format!("{}_{}", parts.next()?, parts.next()?).to_lowercase();
    Some((pid, id, engine))
}

/// An adapter is as busy as its busiest engine, and a process as the busiest engine it uses.
#[derive(Default)]
struct Engines {
    engines: HashMap<String, (String, f64)>,
    processes: HashMap<u32, f64>,
    adapters: Vec<Gpu>,
}

impl Engines {
    fn adapter(&mut self, id: &str) -> &mut Gpu {
        let known = self.adapters.iter().position(|gpu| gpu.id == id);
        let index = known.unwrap_or_else(|| {
            self.adapters.push(Gpu {
                id: id.to_owned(),
                ..Gpu::default()
            });
            self.adapters.len() - 1
        });
        &mut self.adapters[index]
    }

    fn add(&mut self, name: &str, value: f64) {
        let Some((pid, id, engine)) = engine(name) else {
            return;
        };
        match self.engines.get_mut(engine) {
            Some((_, sum)) => *sum += value,
            None => _ = self.engines.insert(engine.to_owned(), (id, value)),
        }
        if let Some(pid) = pid.filter(|&pid| pid != 0) {
            let most = self.processes.entry(pid).or_default();
            *most = most.max(value).min(100.0);
        }
    }

    fn finish(&mut self) -> Option<f64> {
        for (id, sum) in std::mem::take(&mut self.engines).into_values() {
            let adapter = self.adapter(&id);
            adapter.busy = Some(adapter.busy.unwrap_or_default().max(sum).min(100.0));
        }
        // What an adapter keeps in memory doesn't say that it is idle.
        let busy = self.adapters.iter().filter_map(|gpu| gpu.busy);
        busy.reduce(f64::max)
    }
}

impl Source {
    pub(super) fn new() -> Self {
        Self {
            network: Query::new([
                w!("\\Network Interface(*)\\Bytes Received/sec"),
                w!("\\Network Interface(*)\\Bytes Sent/sec"),
            ]),
            io: None,
            gpu: HashMap::new(),
            list: Vec::new(),
        }
    }

    pub(super) fn counters(&mut self) -> Counters {
        let mut sums = [None; 2];
        if let Some(network) = &mut self.network {
            network.sample(|index, _, value| {
                *sums[index].get_or_insert(0.0) += value;
            });
        }
        let [received, sent] = sums.map(|sum| sum.map(Amount::Rate));
        Counters {
            ticks: ticks(),
            ram: status().map(|status| (status.ullTotalPhys - status.ullAvailPhys) as f64),
            received,
            sent,
        }
    }

    pub(super) fn io(&mut self) -> Io {
        let query = self.io.take().or_else(|| {
            Query::new([
                w!("\\PhysicalDisk(_Total)\\Disk Read Bytes/sec"),
                w!("\\PhysicalDisk(_Total)\\Disk Write Bytes/sec"),
                w!("\\GPU Engine(*)\\Utilization Percentage"),
                w!("\\GPU Adapter Memory(*)\\Dedicated Usage"),
                w!("\\GPU Adapter Memory(*)\\Shared Usage"),
            ])
        });
        let Some(mut query) = query else {
            return Io::default();
        };
        let mut disk = [None; 2];
        let mut engines = Engines::default();
        query.sample(|index, name, value| {
            if index < 2 {
                *disk[index].get_or_insert(0.0) += value;
                return;
            }
            let name = String::from_utf16_lossy(name);
            if index == 2 {
                engines.add(&name, value);
            } else if let Some((_, id, _)) = engine(&name) {
                let adapter = engines.adapter(&id);
                *(if index == 3 {
                    &mut adapter.dedicated
                } else {
                    &mut adapter.shared
                }) = Some(value);
            }
        });
        self.io = Some(query);
        let gpu = engines.finish();
        self.gpu = engines.processes;
        let [read, written] = disk.map(|sum| sum.map(Amount::Rate));
        Io {
            gpu,
            gpus: engines.adapters,
            read,
            written,
        }
    }

    pub(super) fn processes(&mut self) -> Vec<Task> {
        let processors = std::thread::available_parallelism().map_or(1, usize::from) as f64;
        let Some(length) = list(&mut self.list) else {
            return Vec::new();
        };
        let known = !self.gpu.is_empty();
        let mut tasks = parse(&self.list, length, |text, length| {
            // SAFETY: The list holds the name at this place, with this many characters.
            let name = unsafe { std::slice::from_raw_parts(text, length) };
            String::from_utf16_lossy(name)
        });
        for task in &mut tasks {
            // A process takes a share of all processors.
            task.cpu /= processors;
            let busy = self.gpu.get(&task.pid).copied().unwrap_or_default();
            task.gpu = known.then_some(GpuWork::Percent(busy));
        }
        tasks
    }

    pub(super) fn forget_processes(&mut self) {
        self.list = Vec::new();
    }
}

fn ticks() -> Option<[f64; 2]> {
    let mut times = [FILETIME::default(); 3];
    let [idle, kernel, user] = &mut times;
    // SAFETY: All three have room for a time.
    if unsafe { GetSystemTimes(idle, kernel, user) } == 0 {
        return None;
    }
    let [idle, kernel, user] = times
        .map(|time| (u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)) as f64);
    // The time of the kernel counts the idle time too.
    Some([kernel - idle + user, idle])
}

/// Fills `room` with the list of all processes and returns how many bytes it has.
fn list(room: &mut Vec<u64>) -> Option<usize> {
    if room.is_empty() {
        room.resize(1 << 17, 0);
    }
    for _ in 0..4 {
        let mut needed = 0;
        let bytes = (room.len() * 8) as u32;
        // SAFETY: The room has that many bytes and is aligned for the list.
        let status = unsafe {
            let room = room.as_mut_ptr().cast::<c_void>();
            NtQuerySystemInformation(SystemProcessInformation, room, bytes, &mut needed)
        };
        if status == 0 {
            return Some(needed as usize);
        }
        if status != STATUS_INFO_LENGTH_MISMATCH {
            return None;
        }
        // Others may start until the next try.
        room.resize((needed.max(bytes) as usize + 65536).div_ceil(8), 0);
    }
    None
}

/// Reads the list. The places of the parts are the same on every Windows with 64 bits.
fn parse(list: &[u64], length: usize, name: impl Fn(*const u16, usize) -> String) -> Vec<Task> {
    const LEAST: usize = 256;
    let word = |at: usize| list[at / 8];
    let mut tasks = Vec::new();
    let mut start = 0;
    while start + LEAST <= length.min(list.len() * 8) {
        let field = |at: usize| word(start + at);
        let pid = field(80) as u32;
        if pid != 0 {
            let letters = field(56) as u16 as usize / 2;
            let text = field(64) as *const u16;
            let mut name = if letters == 0 || text.is_null() {
                String::new()
            } else {
                name(text, letters)
            };
            let ends = name.len().checked_sub(4);
            if let Some(at) = ends.filter(|&at| name.is_char_boundary(at))
                && name[at..].eq_ignore_ascii_case(".exe")
            {
                name.truncate(at);
            }
            tasks.push(Task {
                pid,
                parent: field(88) as u32,
                name,
                start: field(32),
                cpu: (field(40) + field(48)) as f64 / 1e4,
                ram: Some(field(8) as f64),
                gpu: None,
                read: Some(field(232) as f64),
                written: Some(field(240) as f64),
            });
        }
        let next = field(0) as u32 as usize;
        if next == 0 {
            break;
        }
        start += next;
    }
    tasks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_adapter_is_as_busy_as_its_busiest_engine() {
        let mut engines = Engines::default();
        for (name, value) in [
            (
                "pid_4_luid_0x00000000_0x0000D1E8_phys_0_eng_0_engtype_3D",
                30.0,
            ),
            (
                "pid_8_luid_0x00000000_0x0000D1E8_phys_0_eng_0_engtype_3D",
                40.0,
            ),
            (
                "pid_8_luid_0x00000000_0x0000D1E8_phys_0_eng_1_engtype_Copy",
                60.0,
            ),
            (
                "pid_8_luid_0x00000000_0x0000AAAA_phys_0_eng_0_engtype_3D",
                5.0,
            ),
            ("_Total", 99.0),
        ] {
            engines.add(name, value);
        }
        engines.adapter("0x00000000_0x0000bbbb").dedicated = Some(1.0);
        assert_eq!(engines.finish(), Some(70.0));
        let busy = |id: &str| {
            engines
                .adapters
                .iter()
                .find(|gpu| gpu.id == id)
                .unwrap()
                .busy
        };
        assert_eq!(busy("0x00000000_0x0000d1e8"), Some(70.0));
        assert_eq!(busy("0x00000000_0x0000aaaa"), Some(5.0));
        assert_eq!(busy("0x00000000_0x0000bbbb"), None);
        assert_eq!(engines.processes, HashMap::from([(4, 30.0), (8, 60.0)]));
    }

    #[test]
    fn this_process_is_in_the_list() {
        let mut source = Source::new();
        let tasks = source.processes();
        let own = tasks.iter().find(|task| task.pid == std::process::id());
        let own = own.unwrap();
        assert!(own.name.starts_with("token_monitor_rust"), "{own:?}");
        assert!(own.ram.unwrap() > 1e6 && own.start > 0);
        assert!(tasks.iter().any(|task| task.pid == own.parent));
        assert!(tasks.iter().all(|task| task.pid != 0));
    }
}
