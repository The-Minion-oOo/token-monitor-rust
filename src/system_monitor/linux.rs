//! The figures of Linux, from its own files. Graphics are known where the driver tells them.

use super::{Amount, Counters, Gpu, GpuWork, Io, Task};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::Instant;

fn read(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path).map_or_else(|_| String::new(), |text| text.trim().to_owned())
}

fn names(folder: &str) -> Vec<String> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect()
}

/// The figure after `name` in a file with one to a line.
fn figure(text: &str, name: &str) -> Option<f64> {
    let line = text.lines().find_map(|line| line.strip_prefix(name))?;
    line.split_whitespace().next()?.parse().ok()
}

pub(super) fn memory() -> f64 {
    figure(&read("/proc/meminfo"), "MemTotal:").unwrap_or_default() * 1024.0
}

/// Whether `name` is `start` followed by nothing but digits.
fn numbered(name: &str, start: &str) -> bool {
    let rest = name.strip_prefix(start);
    rest.is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit()))
}

/// The bytes received and sent over the links themselves. What a tunnel or a bond carries goes
/// over one of them and would count twice. A container may have only such links.
fn network(text: &str, real: impl Fn(&str) -> bool) -> Option<[f64; 2]> {
    let links: Vec<_> = text
        .lines()
        .skip(2)
        .filter_map(|line| line.trim().split_once(':'))
        .filter(|(name, _)| {
            let virtual_ones = ["veth", "docker", "br-", "virbr"];
            *name != "lo" && !virtual_ones.iter().any(|start| name.starts_with(start))
        })
        .collect();
    let carried = |name: &str| {
        let kinds = ["wg", "tun", "tap", "tailscale", "bond"];
        let vlan = name.rsplit_once('.');
        kinds.iter().any(|kind| numbered(name, kind))
            || vlan.is_some_and(|(_, id)| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
    };
    let pick = |keep: &dyn Fn(&str) -> bool| -> Vec<_> {
        links.iter().filter(|(name, _)| keep(name)).collect()
    };
    let mut chosen = pick(&|name| links.len() == 1 || real(name));
    if chosen.is_empty() {
        chosen = pick(&|name| !carried(name));
    }
    if chosen.is_empty() {
        chosen = pick(&|_| true);
    }
    if chosen.is_empty() {
        return None;
    }
    let mut sums = [0.0; 2];
    for (_, figures) in chosen {
        let figures: Vec<f64> = figures
            .split_whitespace()
            .filter_map(|figure| figure.parse().ok())
            .collect();
        sums[0] += figures.first().copied().unwrap_or_default();
        sums[1] += figures.get(8).copied().unwrap_or_default();
    }
    Some(sums)
}

/// Whether this is a whole disk and not a part of one.
fn whole_disk(name: &str) -> bool {
    let letters = |start: &str| {
        let rest = name.strip_prefix(start);
        rest.is_some_and(|rest| {
            !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_lowercase())
        })
    };
    let drive = name.strip_prefix("nvme").and_then(|rest| {
        let (controller, space) = rest.split_once('n')?;
        let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        (digits(controller) && digits(space)).then_some(())
    });
    ["sd", "vd", "hd", "xvd"].into_iter().any(letters)
        || drive.is_some()
        || numbered(name, "mmcblk")
}

fn disks(text: &str) -> Option<[f64; 2]> {
    let mut sums = None;
    for line in text.lines() {
        let parts: Vec<_> = line.split_whitespace().collect();
        if parts.len() < 10 || !whole_disk(parts[2]) {
            continue;
        }
        let sums = sums.get_or_insert([0.0; 2]);
        for (sum, part) in sums.iter_mut().zip([5, 9]) {
            // A sector has 512 bytes here, whatever the disk says.
            *sum += parts[part].parse::<f64>().unwrap_or_default() * 512.0;
        }
    }
    sums
}

/// How long one kind of engine worked for one user of a graphics card.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Engine {
    nanoseconds: Option<f64>,
    cycles: Option<f64>,
    total: Option<f64>,
    capacity: f64,
    at: Instant,
}

/// What `drm-usage-stats` of the kernel describes: the user, the card and its engines.
fn engines(text: &str, at: Instant) -> Option<(String, String, HashMap<String, Engine>)> {
    let mut found = HashMap::new();
    let (mut client, mut device) = (String::new(), String::new());
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.split_whitespace().next().unwrap_or_default();
        let mut engine = |name: &str, set: fn(&mut Engine, f64)| {
            if let Ok(value) = value.parse() {
                let engine = found.entry(name.to_owned()).or_insert(Engine {
                    nanoseconds: None,
                    cycles: None,
                    total: None,
                    capacity: 1.0,
                    at,
                });
                set(engine, value);
            }
        };
        if key == "drm-client-id" {
            client = value.to_owned();
        } else if key == "drm-pdev" {
            device = value.to_owned();
        } else if let Some(name) = key.strip_prefix("drm-engine-capacity-") {
            engine(name, |engine, value| engine.capacity = value.max(1.0));
        } else if let Some(name) = key.strip_prefix("drm-engine-") {
            engine(name, |engine, value| engine.nanoseconds = Some(value));
        } else if let Some(name) = key.strip_prefix("drm-total-cycles-") {
            engine(name, |engine, value| engine.total = Some(value));
        } else if let Some(name) = key.strip_prefix("drm-cycles-") {
            engine(name, |engine, value| engine.cycles = Some(value));
        }
    }
    (!client.is_empty() && !found.is_empty()).then_some((client, device, found))
}

impl Engine {
    /// How busy it was since `before`, in percent.
    fn busy(&self, before: &Self) -> Option<f64> {
        let cycles = |engine: &Self| Some([engine.cycles?, engine.total?]);
        let share = if let (Some(now), Some(before)) = (cycles(self), cycles(before)) {
            let total = now[1] - before[1];
            (total > 0.0).then(|| (now[0] - before[0]) / total)?
        } else {
            let seconds = self.at.duration_since(before.at).as_secs_f64();
            let time = self.nanoseconds? - before.nanoseconds?;
            (seconds > 0.0).then(|| time / (seconds * 1e9))?
        };
        (share >= 0.0).then(|| (100.0 * share / self.capacity).min(100.0))
    }
}

pub(super) struct Source {
    clients: HashMap<String, Engine>,
}

impl Source {
    pub(super) fn new() -> Self {
        Self {
            clients: HashMap::new(),
        }
    }

    pub(super) fn counters(&mut self) -> Counters {
        let free = figure(&read("/proc/meminfo"), "MemAvailable:");
        let network = network(&read("/proc/net/dev"), |name| {
            Path::new("/sys/class/net")
                .join(name)
                .join("device")
                .exists()
        });
        Counters {
            ticks: ticks(&read("/proc/stat")),
            ram: free.map(|free| memory() - free * 1024.0),
            received: network.map(|[received, _]| Amount::Total(received)),
            sent: network.map(|[_, sent]| Amount::Total(sent)),
        }
    }

    pub(super) fn io(&mut self) -> Io {
        let mut gpus = Vec::new();
        for card in names("/sys/class/drm") {
            if !numbered(&card, "card") {
                continue;
            }
            let device = Path::new("/sys/class/drm").join(&card).join("device");
            let id = fs::canonicalize(&device).ok();
            let id = id.and_then(|path| Some(path.file_name()?.to_str()?.to_owned()));
            let mut gpu = Gpu {
                id: id.unwrap_or(card),
                ..Gpu::default()
            };
            // Some drivers wake a sleeping card to answer.
            if read(device.join("power/runtime_status")) == "suspended" {
                gpu.busy = Some(0.0);
                gpus.push(gpu);
                continue;
            }
            let value = |name: &str| read(device.join(name)).parse().ok();
            gpu.busy = value("gpu_busy_percent");
            gpu.dedicated = value("mem_info_vram_used");
            gpu.total = value("mem_info_vram_total");
            if gpu.busy.is_some() || gpu.dedicated.is_some() {
                gpus.push(gpu);
            }
        }
        let disks = disks(&read("/proc/diskstats"));
        Io {
            gpu: gpus.iter().filter_map(|gpu| gpu.busy).reduce(f64::max),
            gpus,
            read: disks.map(|[read, _]| Amount::Total(read)),
            written: disks.map(|[_, written]| Amount::Total(written)),
        }
    }

    pub(super) fn processes(&mut self) -> Vec<Task> {
        let tick = 1000.0 / rustix::param::clock_ticks_per_second() as f64;
        let ids: Vec<u32> = names("/proc")
            .iter()
            .filter_map(|name| name.parse().ok())
            .collect();
        let gpu = self.graphics(&ids);
        let tasks = ids.iter().filter_map(|pid| {
            let folder = format!("/proc/{pid}");
            let mut task = task(&read(format!("{folder}/stat")), tick)?;
            let io = read(format!("{folder}/io"));
            task.pid = *pid;
            task.ram = figure(&read(format!("{folder}/status")), "VmRSS:").map(|kib| kib * 1024.0);
            task.gpu = gpu.get(pid).map(|busy| GpuWork::Percent(*busy));
            task.read = figure(&io, "read_bytes:");
            task.written = figure(&io, "write_bytes:");
            Some(task)
        });
        tasks.collect()
    }

    /// How busy each process keeps the graphics cards. Only one's own processes tell it. A
    /// process is as busy as its busiest engine, and one user of a card counts once.
    fn graphics(&mut self, ids: &[u32]) -> HashMap<u32, f64> {
        let now = Instant::now();
        let mut next = HashMap::new();
        let mut usage = HashMap::new();
        let mut seen = HashSet::new();
        for pid in ids {
            let mut engines_of = HashMap::<String, f64>::new();
            let mut pending = false;
            for file in names(&format!("/proc/{pid}/fd")) {
                let Ok(target) = fs::read_link(format!("/proc/{pid}/fd/{file}")) else {
                    continue;
                };
                if !target.starts_with("/dev/dri/") {
                    continue;
                }
                let about = read(format!("/proc/{pid}/fdinfo/{file}"));
                let Some((client, device, engines)) = engines(&about, now) else {
                    pending = true;
                    continue;
                };
                let adapter = if device.is_empty() {
                    let name = target.file_name().unwrap_or_default();
                    let link = Path::new("/sys/class/drm").join(name).join("device");
                    let path = fs::canonicalize(link).unwrap_or(target);
                    path.to_string_lossy().into_owned()
                } else {
                    device
                };
                let client = format!("{adapter}/{client}");
                if !seen.insert(client.clone()) {
                    continue;
                }
                for (name, engine) in engines {
                    let key = format!("{client}/{name}");
                    let before = self.clients.get(&key);
                    let busy = before.and_then(|before| engine.busy(before));
                    // A counter may dip for a moment. The larger figure stays until then.
                    let kept = before.filter(|_| busy.is_none()).copied();
                    next.insert(key, kept.unwrap_or(engine));
                    match busy {
                        Some(busy) => {
                            *engines_of.entry(format!("{adapter}/{name}")).or_default() += busy;
                        }
                        None => pending = true,
                    }
                }
            }
            // A user that is new has done something nobody knows yet, which isn't nothing.
            if !pending || !engines_of.is_empty() {
                let busiest = engines_of.into_values().fold(0.0, f64::max);
                usage.insert(*pid, busiest.min(100.0));
            }
        }
        self.clients = next;
        if seen.is_empty() {
            usage.clear();
        }
        usage
    }

    pub(super) fn forget_processes(&mut self) {
        self.clients.clear();
    }
}

fn ticks(text: &str) -> Option<[f64; 2]> {
    let line = text.lines().next()?.strip_prefix("cpu ")?;
    let times: Vec<f64> = line
        .split_whitespace()
        .filter_map(|time| time.parse().ok())
        .collect();
    let [user, nice, system, idle, _, interrupts] = *times.first_chunk::<6>()?;
    Some([user + nice + system + interrupts, idle])
}

/// Reads `stat` of a process. Its name may have brackets and spaces in it.
fn task(text: &str, tick: f64) -> Option<Task> {
    let (start, end) = (text.find('(')?, text.rfind(')')?);
    let parts: Vec<_> = text.get(end + 2..)?.split(' ').collect();
    let number = |at: usize| parts.get(at)?.parse::<f64>().ok();
    Some(Task {
        parent: number(1)? as u32,
        name: text.get(start + 1..end)?.to_owned(),
        start: number(19)? as u64,
        cpu: (number(11)? + number(12)?) * tick,
        ..Task::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const NETWORK: &str = "Inter-| Receive | Transmit
 face |bytes packets errs drop fifo frame compressed multicast|bytes packets
    lo: 900 0 0 0 0 0 0 0 900 0
  eth0: 100 0 0 0 0 0 0 0 10 0
  wg0: 90 0 0 0 0 0 0 0 9 0
docker0: 80 0 0 0 0 0 0 0 8 0";

    #[test]
    fn a_tunnel_counts_only_when_it_is_all_there_is() {
        assert_eq!(network(NETWORK, |name| name == "eth0"), Some([100.0, 10.0]));
        // A container has no real device.
        assert_eq!(network(NETWORK, |_| false), Some([100.0, 10.0]));
        let tunnel = NETWORK.replace("  eth0: 100", "  tun0: 100");
        assert_eq!(network(&tunnel, |_| false), Some([190.0, 19.0]));
        assert_eq!(network("a\nb\n lo: 1 2", |_| true), None);
    }

    #[test]
    fn only_whole_disks_count() {
        for name in ["sda", "vdb", "xvda", "nvme0n1", "mmcblk0"] {
            assert!(whole_disk(name), "{name}");
        }
        for name in ["sda1", "nvme0n1p2", "mmcblk0p1", "loop0", "dm-0", "sr0"] {
            assert!(!whole_disk(name), "{name}");
        }
        let text = "8 0 sda 1 0 4 0 1 0 2 0 0 0 0\n8 1 sda1 1 0 4 0 1 0 2 0 0 0 0";
        assert_eq!(disks(text), Some([2048.0, 1024.0]));
        assert_eq!(disks(""), None);
    }

    #[test]
    fn engines_are_measured_in_time_or_in_cycles() {
        let start = Instant::now();
        let later = start + Duration::from_secs(2);
        let read = |text: &str, at| engines(text, at).unwrap().2["render"];
        let before = read("drm-client-id: 4\ndrm-engine-render: 1000000000 ns", start);
        let now = read("drm-client-id: 4\ndrm-engine-render: 2000000000 ns", later);
        assert_eq!(now.busy(&before), Some(50.0));
        assert_eq!(before.busy(&now), None);
        let text = "drm-client-id: 4\ndrm-pdev: 0000:01:00.0\ndrm-engine-capacity-render: 2\n";
        let cycles = |cycles: u32, total: u32| {
            format!("{text}drm-cycles-render: {cycles}\ndrm-total-cycles-render: {total}")
        };
        let before = read(&cycles(0, 0), start);
        assert_eq!(read(&cycles(50, 100), later).busy(&before), Some(25.0));
        assert!(engines("pos: 0\nflags: 02", start).is_none());
    }

    #[test]
    fn a_name_may_have_brackets() {
        // The state, the parent, nine others, the two times, six others and the start.
        let text = "12 (a (b) c) S 7 0 0 0 0 0 0 0 0 0 30 20 0 0 0 0 0 0 777 0";
        let task = task(text, 10.0).unwrap();
        assert_eq!((task.name.as_str(), task.parent), ("a (b) c", 7));
        assert_eq!((task.cpu, task.start), (500.0, 777));
    }
}
