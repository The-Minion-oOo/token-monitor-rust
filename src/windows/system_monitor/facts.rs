//! What is only worth knowing while the processes or the device are on screen: which app a
//! process belongs to, its icon, temperatures and what this computer is made of. Some of it can
//! take long, so a thread of its own finds it. It ends with the last page that asks.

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

use crate::system_monitor::Process;
use eframe::egui::{ColorImage, Context};
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Programs that start others without being the app these belong to.
const LAUNCHERS: [&str; 20] = [
    "bash",
    "csh",
    "dash",
    "fish",
    "ksh",
    "nu",
    "sh",
    "tcsh",
    "zsh",
    "explorer",
    "services",
    "svchost",
    "systemd",
    "cmd",
    "powershell",
    "pwsh",
    "gnome-shell",
    "plasmashell",
    "launchd",
    "init",
];
const MOST_ICONS: usize = 64;
const SENSORS_EACH: Duration = Duration::from_millis(2850);
/// After a failure they are left alone for a while.
const SENSORS_AGAIN: Duration = Duration::from_secs(60);
const DEVICE_EACH: Duration = Duration::from_secs(60);

/// A process that keeps its identity when its number is used again.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct Identity {
    pub pid: u32,
    pub start: u64,
}

impl Identity {
    pub(super) fn of(process: &Process) -> Self {
        Self {
            pid: process.pid,
            start: process.start,
        }
    }
}

/// The app a process belongs to: its oldest process and its name.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct App {
    pub root: u32,
    pub name: Arc<str>,
}

/// The processes with the app of each.
#[derive(Clone, Default)]
pub(super) struct Table {
    pub revision: u64,
    pub processes: Arc<[Process]>,
    pub apps: Vec<App>,
}

/// A graphics card of this computer, by the name its readings have too.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Adapter {
    pub id: String,
    pub name: String,
    pub integrated: Option<bool>,
    pub memory: Option<f64>,
    pub shared: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct AdapterSensors {
    pub id: String,
    pub asleep: bool,
    pub celsius: Option<f64>,
    pub megahertz: Option<f64>,
    pub fan: Option<f64>,
    pub watts: Option<f64>,
}

/// The cores of an Apple processor, fast and efficient ones, with what they run at.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Cores {
    pub fast: u32,
    pub efficient: u32,
    pub gpu: u32,
    pub gigahertz: Option<[f64; 2]>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Sensors {
    pub cpu_celsius: Option<f64>,
    pub cpu_watts: Option<f64>,
    pub cpu_gigahertz: Option<f64>,
    pub gpu_celsius: Option<f64>,
    pub gpu_watts: Option<f64>,
    pub gpus: Vec<AdapterSensors>,
    pub cores: Option<Cores>,
}

/// What this computer is.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Device {
    pub model: Option<String>,
    pub system: String,
    pub build: Option<String>,
    pub kernel: Option<String>,
    pub processor: String,
    pub threads: usize,
    /// `None` when the system doesn't list them.
    pub gpus: Option<Vec<Adapter>>,
    pub gpu: Option<String>,
    pub uptime: f64,
    /// All bytes of the disk with the user's files, and the free ones.
    pub storage: Option<[f64; 2]>,
}

impl Device {
    fn read() -> Self {
        let mut device = platform::device();
        device.threads = std::thread::available_parallelism().map_or(1, usize::from);
        device
    }
}

/// What a page wants to know now.
#[derive(Default)]
pub(super) struct Question {
    pub processes: Option<(u64, Arc<[Process]>)>,
    pub icons: Vec<Process>,
    pub sensors: bool,
    pub device: bool,
}

#[derive(Default)]
struct Answers {
    table: Option<Arc<Table>>,
    /// An icon that is missing says that there is none.
    icons: Vec<(Identity, Option<ColorImage>)>,
    sensors: Option<Sensors>,
    device: Option<Option<Device>>,
}

/// Asks the thread and keeps what it found.
pub(super) struct Facts {
    questions: Option<Sender<Question>>,
    answers: Arc<Mutex<Answers>>,
    pub table: Option<Arc<Table>>,
    asked_table: u64,
    icons: HashMap<Identity, Option<ColorImage>>,
    asked_icons: Vec<Identity>,
    pub sensors: Option<Sensors>,
    asked_sensors: Option<Instant>,
    pub device: Option<(Option<Device>, Instant)>,
    asked_device: bool,
}

impl Default for Facts {
    fn default() -> Self {
        Self {
            questions: None,
            answers: Arc::default(),
            table: None,
            asked_table: 0,
            icons: HashMap::new(),
            asked_icons: Vec::new(),
            sensors: None,
            asked_sensors: None,
            device: None,
            asked_device: false,
        }
    }
}

impl Facts {
    /// Takes what was found since the last frame.
    pub(super) fn follow(&mut self) {
        let answers = std::mem::take(&mut *self.answers.lock().expect("Facts"));
        if let Some(table) = answers.table {
            let known = |id: &Identity| {
                let mut processes = table.processes.iter();
                processes.any(|process| Identity::of(process) == *id)
            };
            self.icons.retain(|id, _| known(id));
            self.table = Some(table);
        }
        for (id, icon) in answers.icons {
            self.asked_icons.retain(|asked| *asked != id);
            self.icons.insert(id, icon);
        }
        if answers.sensors.is_some() {
            self.sensors = answers.sensors;
        }
        if let Some(device) = answers.device {
            self.device = Some((device, Instant::now()));
            self.asked_device = false;
        }
    }

    /// The icon of a process, once it is known whether it has one.
    pub(super) fn icon(&self, id: Identity) -> Option<&Option<ColorImage>> {
        self.icons.get(&id)
    }

    /// Asks for the apps of a new list, for icons, and now and then for the sensors.
    pub(super) fn ask(
        &mut self,
        ctx: &Context,
        processes: Option<(u64, &Arc<[Process]>)>,
        icons: impl Iterator<Item = Process>,
        [sensors, device]: [bool; 2],
    ) {
        let now = Instant::now();
        let mut question = Question::default();
        if let Some((revision, processes)) = processes
            && self.asked_table != revision
        {
            self.asked_table = revision;
            question.processes = Some((revision, Arc::clone(processes)));
        }
        for process in icons {
            let id = Identity::of(&process);
            if self.asked_icons.len() >= 12 {
                break;
            }
            if !self.icons.contains_key(&id) && !self.asked_icons.contains(&id) {
                self.asked_icons.push(id);
                question.icons.push(process);
            }
        }
        let due = |at: Option<Instant>, each| at.is_none_or(|at| now.duration_since(at) >= each);
        if sensors && due(self.asked_sensors, SENSORS_EACH) {
            self.asked_sensors = Some(now);
            question.sensors = true;
        }
        let read = self.device.as_ref().map(|(_, at)| *at);
        if device && !self.asked_device && due(read, DEVICE_EACH) {
            self.asked_device = true;
            question.device = true;
        }
        let asks = question.processes.is_some()
            || !question.icons.is_empty()
            || question.sensors
            || question.device;
        if !asks {
            return;
        }
        let questions = self.questions.get_or_insert_with(|| {
            let (sender, questions) = channel();
            let answers = Arc::clone(&self.answers);
            let (ctx, window) = (ctx.clone(), ctx.viewport_id());
            let wake = move || ctx.request_repaint_of(window);
            let thread = std::thread::Builder::new().name("system-facts".into());
            let _ = thread.spawn(move || answer(&questions, &answers, wake));
            sender
        });
        let _ = questions.send(question);
    }
}

fn answer(questions: &Receiver<Question>, answers: &Mutex<Answers>, wake: impl Fn()) {
    let mut apps = platform::Apps::new();
    let mut sensors = None;
    let mut rests: Option<Instant> = None;
    let mut icons = Vec::<(String, Option<ColorImage>)>::new();
    while let Ok(mut question) = questions.recv() {
        // Whatever took long, only the newest list still matters.
        for next in questions.try_iter() {
            question.processes = next.processes.or(question.processes);
            question.icons.extend(next.icons);
            question.sensors |= next.sensors;
            question.device |= next.device;
        }
        if let Some((revision, processes)) = question.processes {
            let table = Table {
                revision,
                apps: group(&processes, platform::bundle, |process| apps.name(process)),
                processes,
            };
            answers.lock().expect("Facts").table = Some(Arc::new(table));
            wake();
        }
        for process in question.icons {
            let icon = apps.icon_key(&process).and_then(|key| {
                if let Some((_, icon)) = icons.iter().find(|(known, _)| *known == key) {
                    return icon.clone();
                }
                let icon = apps.icon(&key);
                if icons.len() >= MOST_ICONS {
                    icons.remove(0);
                }
                icons.push((key, icon.clone()));
                icon
            });
            let mut answers = answers.lock().expect("Facts");
            answers.icons.push((Identity::of(&process), icon));
            drop(answers);
            wake();
        }
        if question.sensors && rests.is_none_or(|until| Instant::now() >= until) {
            let reader = sensors.get_or_insert_with(platform::SensorReader::new);
            let found = reader.read();
            rests = found.is_none().then(|| Instant::now() + SENSORS_AGAIN);
            answers.lock().expect("Facts").sensors = Some(found.unwrap_or_default());
        }
        if question.device {
            answers.lock().expect("Facts").device = Some(Some(Device::read()));
            wake();
        }
    }
}

/// Finds the app of each process. `bundle` names the folder of an app where a system has such,
/// and then its oldest process stands for it. Elsewhere a process belongs to the one that
/// started it, up to the first that is no launcher.
fn group(
    processes: &[Process],
    mut bundle: impl FnMut(&Process) -> Option<String>,
    mut name: impl FnMut(&Process) -> Option<String>,
) -> Vec<App> {
    let by_pid: HashMap<u32, &Process> = processes.iter().map(|row| (row.pid, row)).collect();
    let bundles: Vec<_> = processes.iter().map(&mut bundle).collect();
    let mut oldest = HashMap::<&str, &Process>::new();
    for (process, bundle) in processes.iter().zip(&bundles) {
        if let Some(bundle) = bundle {
            let root = oldest.entry(bundle).or_insert(process);
            if (process.start, process.pid) < (root.start, root.pid) {
                *root = process;
            }
        }
    }
    let mut names = HashMap::<u32, Arc<str>>::new();
    let apps = processes.iter().zip(&bundles).map(|(process, bundle)| {
        if let Some(bundle) = bundle {
            let folder = bundle.rsplit('/').next().unwrap_or(bundle);
            let end = folder.len().saturating_sub(4);
            return App {
                root: oldest[bundle.as_str()].pid,
                name: folder.get(..end).unwrap_or(folder).into(),
            };
        }
        let mut root = process;
        let mut steps = 0;
        while root.parent > 1 && steps < processes.len() {
            let Some(parent) = by_pid.get(&root.parent) else {
                break;
            };
            // A number that is used again names a process that is younger than its child.
            let younger = parent.start != 0 && root.start != 0 && parent.start > root.start;
            let launches = LAUNCHERS
                .iter()
                .any(|name| parent.name.eq_ignore_ascii_case(name));
            if younger || launches || parent.pid == root.pid {
                break;
            }
            root = parent;
            steps += 1;
        }
        let name = names.entry(root.pid).or_insert_with(|| {
            let name = name(root).filter(|name| !name.is_empty());
            name.unwrap_or_else(|| display_name(root)).into()
        });
        App {
            root: root.pid,
            name: Arc::clone(name),
        }
    });
    apps.collect()
}

/// The name of a process, or its number when it has none.
pub(super) fn display_name(process: &Process) -> String {
    if process.name.is_empty() {
        process.pid.to_string()
    } else {
        process.name.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, parent: u32, start: u64, name: &str) -> Process {
        Process {
            pid,
            parent,
            start,
            name: name.into(),
            ..Process::default()
        }
    }

    #[test]
    fn a_process_belongs_to_the_app_that_started_it() {
        let processes = [
            process(10, 1, 5, "explorer"),
            process(20, 10, 6, "code"),
            process(21, 20, 7, "code"),
            process(30, 21, 8, "PowerShell"),
            process(31, 30, 9, "node"),
            // The number of its parent went to a younger process.
            process(40, 41, 3, "old"),
            process(41, 10, 9, "young"),
            // Two that name each other don't hold it up.
            process(50, 51, 0, "a"),
            process(51, 50, 0, "b"),
        ];
        let name = |process: &Process| (process.pid == 20).then(|| "Visual Studio Code".into());
        let apps = group(&processes, |_| None, name);
        let found: Vec<_> = apps.iter().map(|app| (app.root, &*app.name)).collect();
        let code = (20, "Visual Studio Code");
        assert_eq!(found[1..5], [code, code, code, (31, "node")]);
        assert_eq!(found[0], (10, "explorer"));
        assert_eq!(found[5..7], [(40, "old"), (41, "young")]);
        assert_eq!(found.len(), 9);
    }

    #[test]
    fn the_oldest_process_stands_for_a_bundle() {
        let processes = [
            process(9, 1, 50, "Helper"),
            process(7, 1, 20, "Safari"),
            process(8, 1, 20, "Web"),
        ];
        let bundle = |_: &Process| Some("/Applications/Safari.app".to_owned());
        let apps = group(&processes, bundle, |_| None);
        assert!(
            apps.iter()
                .all(|app| app.root == 7 && &*app.name == "Safari")
        );
    }

    /// Reads this computer, whatever it has.
    #[test]
    fn this_computer_is_known() {
        let device = Device::read();
        assert!(!device.system.is_empty() && device.threads > 0 && device.uptime > 0.0);
        let [total, free] = device.storage.unwrap();
        assert!(total > 0.0 && free <= total);
        assert!(!device.processor.is_empty() || !cfg!(windows));
        let mut sampler = crate::system_monitor::Sampler::new();
        let processes = sampler.processes();
        let mut apps = platform::Apps::new();
        let own = processes.iter().find(|row| row.pid == std::process::id());
        let own = own.unwrap();
        #[cfg(windows)]
        {
            let key = apps.icon_key(own).unwrap();
            assert!(key.to_lowercase().ends_with(".exe"), "{key}");
            // Not a process any more.
            let gone = Process {
                start: own.start + 1,
                ..own.clone()
            };
            assert!(apps.icon_key(&gone).is_none());
            let icon = apps.icon("C:\\Windows\\explorer.exe").unwrap();
            assert!(
                icon.resolution()[0] >= 32 && icon.pixels().iter().any(|pixel| pixel.a() == 255)
            );
        }
        let _ = apps.name(own);
        let apps = group(&processes, platform::bundle, |_| None);
        assert_eq!(apps.len(), processes.len());
    }
}
