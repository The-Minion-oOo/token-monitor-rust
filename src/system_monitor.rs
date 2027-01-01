//! How busy this computer is: processor, memory, graphics, network and disk, and which programs
//! keep it so. Nothing runs before someone looks at it or shares it with a Hub.

pub(crate) mod service;
mod storage;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
use mac as platform;
#[cfg(windows)]
use windows as platform;
#[cfg(windows)]
pub(crate) use windows::Query;

use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Instant;

/// Outside Windows the disks and the graphics cards are read less often, because it costs more.
const IO_SECONDS: f64 = if cfg!(windows) { 0.0 } else { 1.9 };
/// More than this is no number that JavaScript keeps exactly.
const MOST: f64 = 9_007_199_254_740_991.0;

/// A figure as the system tells it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Amount {
    /// Counted since some start, so only the difference between two of them says something.
    #[cfg_attr(windows, allow(dead_code))]
    Total(f64),
    /// By the second already.
    #[cfg_attr(not(windows), allow(dead_code))]
    Rate(f64),
}

impl Amount {
    /// How much there was by the second since `before`.
    fn since(now: Option<Self>, before: Option<Self>, seconds: f64) -> Option<f64> {
        match (now?, before) {
            (Self::Rate(rate), _) => Some(rate),
            (Self::Total(now), Some(Self::Total(before))) => rate(now, before, seconds),
            _ => None,
        }
    }
}

fn rate(now: f64, before: f64, seconds: f64) -> Option<f64> {
    (now >= before && seconds > 0.0).then(|| (now - before) / seconds)
}

/// One graphics card, named as the list of the device names it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Gpu {
    pub id: String,
    pub busy: Option<f64>,
    /// Memory of its own, memory it shares with the computer, and how much of its own it has.
    pub dedicated: Option<f64>,
    pub shared: Option<f64>,
    pub total: Option<f64>,
}

/// What can be read every second.
#[derive(Default)]
struct Counters {
    /// The time all processors were busy and idle.
    ticks: Option<[f64; 2]>,
    ram: Option<f64>,
    received: Option<Amount>,
    sent: Option<Amount>,
}

#[derive(Default)]
struct Io {
    gpu: Option<f64>,
    gpus: Vec<Gpu>,
    read: Option<Amount>,
    written: Option<Amount>,
}

/// One process as the system lists it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Task {
    pid: u32,
    parent: u32,
    name: String,
    /// Tells it from a later process with the same number.
    start: u64,
    /// The milliseconds a processor worked for it.
    cpu: f64,
    ram: Option<f64>,
    gpu: Option<GpuWork>,
    read: Option<f64>,
    written: Option<f64>,
}

/// How a system tells the work of a graphics card for one process.
#[derive(Clone, Copy, Debug, PartialEq)]
enum GpuWork {
    Percent(f64),
    /// In nanoseconds since it started.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Time(f64),
}

/// A value the monitor shows.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum Field {
    Cpu,
    Ram,
    Gpu,
    Received,
    Sent,
    Read,
    Written,
    /// The share of the disk with the user's files that is in use.
    Storage,
}

/// How busy a computer is at one moment. What a system doesn't tell is missing.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Reading {
    /// In milliseconds since 1970.
    pub at: i64,
    pub cpu: Option<f64>,
    pub ram: f64,
    pub total: f64,
    pub gpu: Option<f64>,
    pub received: Option<f64>,
    pub sent: Option<f64>,
    pub read: Option<f64>,
    pub written: Option<f64>,
    pub storage: Option<storage::Room>,
    pub gpus: Vec<Gpu>,
}

impl Reading {
    pub(crate) fn get(&self, field: Field) -> Option<f64> {
        match field {
            Field::Cpu => self.cpu,
            Field::Ram => Some(self.ram),
            Field::Gpu => self.gpu,
            Field::Received => self.received,
            Field::Sent => self.sent,
            Field::Read => self.read,
            Field::Written => self.written,
            Field::Storage => {
                let [total, free] = self.storage?;
                Some((total - free) / total * 100.0)
            }
        }
    }

    /// What a Hub may know. It has no names of programs and none of the graphics cards.
    pub(crate) fn shared(&self, device: &str) -> Option<Value> {
        let mut row = json!({
            "deviceId": device,
            "cpu": self.cpu,
            "ram": self.ram,
            "gpu": self.gpu,
            "rx": self.received,
            "tx": self.sent,
            "read": self.read,
            "write": self.written,
            "total": self.total,
        });
        if let Some([total, free]) = self.storage {
            row["storage"] = json!({ "total": total, "free": free });
        }
        Self::parse(&row).map(|_| row)
    }

    /// Reads what a device shared. Anything that can't be true is refused as a whole.
    pub(crate) fn parse(row: &Value) -> Option<(String, Self)> {
        let device = row.get("deviceId")?.as_str()?;
        if device.trim().is_empty()
            || device.encode_utf16().count() > 200
            || device.contains(['\r', '\n'])
        {
            return None;
        }
        let value = |name: &str, most: f64| match row.get(name) {
            None | Some(Value::Null) => Some(None),
            Some(value) => {
                let value = value.as_f64()?;
                (0.0..=most).contains(&value).then_some(Some(value))
            }
        };
        let total = value("total", MOST)??;
        let ram = value("ram", MOST)??;
        if total == 0.0 || ram > total {
            return None;
        }
        let storage = match row.get("storage") {
            None | Some(Value::Null) => None,
            Some(room) => {
                let bytes = |name: &str| room.get(name)?.as_f64();
                Some([bytes("total")?, bytes("free")?])
                    .filter(|room| storage::holds(*room))?
                    .into()
            }
        };
        let reading = Self {
            at: 0,
            cpu: value("cpu", 100.0)?,
            ram,
            total,
            gpu: value("gpu", 100.0)?,
            received: value("rx", MOST)?,
            sent: value("tx", MOST)?,
            read: value("read", MOST)?,
            written: value("write", MOST)?,
            storage,
            gpus: Vec::new(),
        };
        Some((device.to_owned(), reading))
    }
}

/// How much one process does.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Process {
    pub pid: u32,
    pub parent: u32,
    pub start: u64,
    pub name: String,
    /// On Windows a share of all processors, elsewhere of one of them.
    pub cpu: Option<f64>,
    pub gpu: Option<f64>,
    pub ram: Option<f64>,
    pub read: Option<f64>,
    pub written: Option<f64>,
}

impl Process {
    pub(crate) fn get(&self, field: Field) -> Option<f64> {
        match field {
            Field::Cpu => self.cpu,
            Field::Ram => self.ram,
            Field::Gpu => self.gpu,
            Field::Read => self.read,
            Field::Written => self.written,
            Field::Received | Field::Sent | Field::Storage => None,
        }
    }
}

/// Takes the readings. It keeps the last figures, because most only count up.
pub(crate) struct Sampler {
    source: platform::Source,
    began: Instant,
    total: f64,
    ticks: Option<[f64; 2]>,
    counters: (f64, Counters),
    io: Option<(f64, Io)>,
    /// What the last look at the disks and the graphics cards said.
    kept: (Option<f64>, Vec<Gpu>, Option<f64>, Option<f64>),
    tasks: (f64, HashMap<u32, Task>),
    volume: storage::Volume,
}

impl Sampler {
    pub(crate) fn new() -> Self {
        Self {
            source: platform::Source::new(),
            began: Instant::now(),
            total: platform::memory(),
            ticks: None,
            counters: Default::default(),
            io: None,
            kept: Default::default(),
            tasks: Default::default(),
            volume: Default::default(),
        }
    }

    /// Whether the disk was asked how full it is.
    fn knows_storage(&self) -> bool {
        self.volume.known()
    }

    /// Takes a reading. Without `io` it says nothing about the disks and the graphics cards.
    pub(crate) fn sample(&mut self, io: bool) -> Reading {
        let now = self.began.elapsed().as_secs_f64();
        let counters = self.source.counters();
        let (last, before) = &self.counters;
        let seconds = now - last;
        let cpu = counters.ticks.zip(self.ticks).and_then(|(now, before)| {
            let [busy, idle] = [now[0] - before[0], now[1] - before[1]];
            (busy >= 0.0 && idle >= 0.0 && busy + idle > 0.0).then(|| 100.0 * busy / (busy + idle))
        });
        let received = Amount::since(counters.received, before.received, seconds);
        let sent = Amount::since(counters.sent, before.sent, seconds);
        let due = self
            .io
            .as_ref()
            .is_none_or(|(at, _)| now - at >= IO_SECONDS);
        if io && due {
            let next = self.source.io();
            let (at, before) = self.io.take().unwrap_or_default();
            let seconds = now - at;
            let since = |now, before| Amount::since(now, before, seconds);
            self.kept = (
                next.gpu,
                next.gpus.clone(),
                since(next.read, before.read),
                since(next.written, before.written),
            );
            self.io = Some((now, next));
        }
        let (gpu, gpus, read, written) = if io {
            self.kept.clone()
        } else {
            Default::default()
        };
        let reading = Reading {
            at: chrono::Utc::now().timestamp_millis(),
            cpu,
            ram: counters.ram.unwrap_or_default().clamp(0.0, self.total),
            total: self.total,
            gpu,
            received,
            sent,
            read,
            written,
            storage: self.volume.room(),
            gpus,
        };
        self.ticks = counters.ticks;
        self.counters = (now, counters);
        reading
    }

    /// Lists what runs. The first list knows no rates yet.
    pub(crate) fn processes(&mut self) -> Vec<Process> {
        let now = self.began.elapsed().as_secs_f64();
        let tasks = self.source.processes();
        let (at, before) = &self.tasks;
        let seconds = now - at;
        let rows = tasks.iter().map(|task| {
            let before = before.get(&task.pid).filter(|old| old.start == task.start);
            let since =
                |value: fn(&Task) -> Option<f64>| rate(value(task)?, value(before?)?, seconds);
            let time = |task: &Task| match task.gpu {
                Some(GpuWork::Time(time)) => Some(time),
                _ => None,
            };
            Process {
                pid: task.pid,
                parent: task.parent,
                start: task.start,
                name: task.name.clone(),
                cpu: since(|task| Some(task.cpu)).map(|busy| busy / 10.0),
                gpu: match task.gpu {
                    Some(GpuWork::Percent(percent)) => Some(percent),
                    // A billion nanoseconds in a second is all of it.
                    _ => since(time).map(|busy| (busy / 1e7).min(100.0)),
                },
                ram: task.ram,
                read: since(|task| task.read),
                written: since(|task| task.written),
            }
        });
        let rows = rows.collect();
        self.tasks = (
            now,
            tasks.into_iter().map(|task| (task.pid, task)).collect(),
        );
        rows
    }

    /// Nobody looks at the processes any more, so their figures go.
    pub(crate) fn forget_processes(&mut self) {
        self.tasks = Default::default();
        self.source.forget_processes();
    }
}

#[cfg(test)]
mod tests;
