//! Apps, sensors and hardware on Linux. An app is what a desktop file describes, and the rest
//! is in files that everyone may read.

use super::{Adapter, AdapterSensors, Device, LAUNCHERS, Sensors};
use crate::system_monitor::Process;
use crate::windows::service_icon;
use eframe::egui::ColorImage;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const INDEX_FOR: Duration = Duration::from_secs(300);
/// Programs that run others and say nothing about which app this is.
const RUNTIMES: [&str; 6] = ["node", "nodejs", "perl", "java", "dotnet", "electron"];

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    name: String,
    icon: Option<String>,
    command: Option<String>,
    window: Option<String>,
}

/// Reads the first group of a desktop file.
fn entry(text: &str) -> Option<Entry> {
    let mut keys = HashMap::<&str, &str>::new();
    let mut inside = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == "[Desktop Entry]";
        } else if inside
            && !line.starts_with('#')
            && let Some((key, value)) = line.split_once('=')
        {
            keys.entry(key.trim()).or_insert(value.trim());
        }
    }
    let get = |key: &str| keys.get(key).copied().filter(|value| !value.is_empty());
    if get("Type") != Some("Application") || get("Hidden") == Some("true") {
        return None;
    }
    Some(Entry {
        name: get("Name")?.to_owned(),
        icon: get("Icon").map(str::to_owned),
        command: get("Exec").and_then(command),
        window: get("StartupWMClass").map(str::to_lowercase),
    })
}

/// The words of a command, where quotes hold one together.
fn words(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let (mut quoted, mut escaped) = (false, false);
    for letter in command.chars() {
        if escaped {
            word.get_or_insert_default().push(letter);
            escaped = false;
        } else if quoted && letter == '\\' {
            escaped = true;
        } else if letter == '"' {
            quoted = !quoted;
            word.get_or_insert_default();
        } else if letter.is_whitespace() && !quoted {
            words.extend(word.take());
        } else {
            word.get_or_insert_default().push(letter);
        }
    }
    words.extend(word);
    words
}

/// The program that a desktop file starts, behind `env` and inside `flatpak run`.
fn command(line: &str) -> Option<String> {
    let words = words(line);
    let named = |word: &String, name: &str| base(word) == name;
    let mut rest = words.iter().peekable();
    if rest.next_if(|word| named(word, "env")).is_some() {
        while rest
            .next_if(|word| word.starts_with('-') || word.contains('=') && !word.starts_with('/'))
            .is_some()
        {}
    }
    let program = rest.next()?;
    if named(program, "flatpak") {
        let mut inner = words
            .iter()
            .filter_map(|word| word.strip_prefix("--command="));
        return inner.next().map(str::to_owned);
    }
    Some(program.clone())
}

fn base(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_default()
}

/// The folders with applications and icons, one's own first.
fn data_folders() -> Vec<PathBuf> {
    let home = home();
    let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let own = set("XDG_DATA_HOME").map_or_else(|| home.join(".local/share"), PathBuf::from);
    let system = set("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let mut folders = vec![own];
    folders.extend(std::env::split_paths(&system));
    folders.push(home.join(".local/share/flatpak/exports/share"));
    folders.push("/var/lib/flatpak/exports/share".into());
    folders.push("/var/lib/snapd/desktop".into());
    let mut seen = HashSet::new();
    folders.retain(|folder| !folder.as_os_str().is_empty() && seen.insert(folder.clone()));
    folders
}

/// Whether a key names one app. Many scripts share a runtime in the folders of the system.
fn names_an_app(key: &str) -> bool {
    let program = base(key).to_lowercase();
    let versioned = |name: &str| {
        let rest = program.strip_prefix(name);
        rest.is_some_and(|rest| {
            rest.bytes()
                .all(|byte| byte == b'.' || byte.is_ascii_digit())
        })
    };
    let runtime = LAUNCHERS[..9].contains(&program.as_str())
        || RUNTIMES.contains(&program.as_str())
        || versioned("python")
        || versioned("ruby");
    let folders = [
        "/bin/",
        "/sbin/",
        "/lib/",
        "/lib32/",
        "/lib64/",
        "/libexec/",
    ];
    !runtime || key.starts_with('/') && !folders.iter().any(|folder| key.contains(folder))
}

/// The apps by the path of their program, its name, the class of their windows and their ID.
fn index(folders: &[PathBuf]) -> HashMap<String, Entry> {
    let mut known = HashMap::new();
    let mut seen = HashSet::new();
    for folder in folders {
        let root = folder.join("applications");
        let mut open = vec![root.clone()];
        while let Some(folder) = open.pop() {
            for file in fs::read_dir(folder).into_iter().flatten().flatten() {
                let path = file.path();
                if file.file_type().is_ok_and(|kind| kind.is_dir()) && open.len() < 64 {
                    open.push(path);
                    continue;
                }
                let id = path.strip_prefix(&root).ok().and_then(Path::to_str);
                let id = id.and_then(|id| Some(id.strip_suffix(".desktop")?.replace('/', "-")));
                let Some(id) = id.filter(|id| !seen.contains(id)) else {
                    continue;
                };
                let entry = fs::read_to_string(&path).ok().and_then(|text| entry(&text));
                seen.insert(id.clone());
                let Some(entry) = entry else {
                    continue;
                };
                let mut keys = Vec::new();
                if let Some(command) = &entry.command {
                    if command.starts_with('/')
                        && let Ok(real) = fs::canonicalize(command)
                    {
                        keys.extend(real.to_str().map(str::to_owned));
                    }
                    keys.push(base(command).to_lowercase());
                }
                keys.extend(entry.window.clone());
                keys.push(id.to_lowercase());
                keys.extend(id.rsplit('.').next().map(str::to_lowercase));
                for key in keys.into_iter().filter(|key| names_an_app(key)) {
                    known.entry(key).or_insert_with(|| entry.clone());
                }
            }
        }
    }
    known
}

/// The file with an icon, the largest picture first.
fn icon_file(icon: &str) -> Option<PathBuf> {
    let usable = |path: &PathBuf| {
        fs::metadata(path).is_ok_and(|about| about.is_file() && about.len() <= 262_144)
    };
    if icon.starts_with('/') {
        return Some(PathBuf::from(icon)).filter(usable);
    }
    let home = home();
    let mut themes = vec![home.join(".local/share/icons"), home.join(".icons")];
    themes.extend(data_folders().iter().map(|folder| folder.join("icons")));
    const SIZES: [&str; 7] = [
        "256x256", "128x128", "96x96", "64x64", "48x48", "scalable", "32x32",
    ];
    for theme in themes {
        for size in SIZES {
            let kind = if size == "scalable" { "svg" } else { "png" };
            let folder = theme.join("hicolor").join(size).join("apps");
            let file = folder.join(format!("{icon}.{kind}"));
            if usable(&file) {
                return Some(file);
            }
        }
    }
    let pixmaps = Path::new("/usr/share/pixmaps");
    let mut files = ["png", "svg"]
        .map(|kind| pixmaps.join(format!("{icon}.{kind}")))
        .into_iter();
    files.find(usable)
}

pub(super) struct Apps {
    known: Option<(Instant, HashMap<String, Entry>)>,
}

/// Linux has no folders that are apps.
pub(super) fn bundle(_: &Process) -> Option<String> {
    None
}

impl Apps {
    pub(super) fn new() -> Self {
        Self { known: None }
    }

    fn entry(&mut self, process: &Process) -> Option<&Entry> {
        let old = self
            .known
            .as_ref()
            .is_none_or(|(at, _)| at.elapsed() > INDEX_FOR);
        if old {
            self.known = Some((Instant::now(), index(&data_folders())));
        }
        let (_, known) = self.known.as_ref()?;
        let folder = PathBuf::from(format!("/proc/{}", process.pid));
        // The programs of others can't be read, but how they were called can.
        let program = fs::read_link(folder.join("exe"))
            .ok()
            .and_then(|path| path.to_str().map(str::to_owned))
            .or_else(|| {
                let line = fs::read(folder.join("cmdline")).ok()?;
                let first = line.split(|&byte| byte == 0).next()?;
                Some(String::from_utf8_lossy(first).into_owned())
            });
        let found = program.and_then(|program| {
            let program = program.strip_suffix(" (deleted)").unwrap_or(&program);
            let name = base(program).to_lowercase();
            known.get(program).or_else(|| known.get(&name))
        });
        if found.is_some() {
            // Another process may have the number by now.
            let stat = fs::read_to_string(folder.join("stat")).ok()?;
            let rest = stat.get(stat.rfind(')')? + 2..)?;
            let start = rest.split(' ').nth(19)?.parse::<u64>().ok()?;
            return found.filter(|_| start == process.start);
        }
        known.get(&process.name.to_lowercase())
    }

    pub(super) fn name(&mut self, process: &Process) -> Option<String> {
        self.entry(process).map(|entry| entry.name.clone())
    }

    pub(super) fn icon_key(&mut self, process: &Process) -> Option<String> {
        self.entry(process)?.icon.clone()
    }

    pub(super) fn icon(&self, icon: &str) -> Option<ColorImage> {
        service_icon::file_image(&icon_file(icon)?)
    }
}

fn text(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path).map_or_else(|_| String::new(), |text| text.trim().to_owned())
}

fn figure(path: impl AsRef<Path>, scale: f64) -> Option<f64> {
    text(path).parse::<f64>().ok().map(|value| value / scale)
}

fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect()
}

fn numbered(name: &str, start: &str, end: &str) -> bool {
    let rest = name
        .strip_prefix(start)
        .and_then(|rest| rest.strip_suffix(end));
    rest.is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit()))
}

/// The graphics cards as folders of the devices, with their names there.
fn cards(root: &Path) -> Vec<(String, PathBuf)> {
    let folder = root.join("class/drm");
    let mut cards = names(&folder);
    cards.retain(|card| numbered(card, "card", ""));
    cards.sort();
    let place = |card: &String| {
        let path = fs::canonicalize(folder.join(card).join("device")).ok()?;
        Some((path.file_name()?.to_str()?.to_owned(), path))
    };
    cards.iter().filter_map(place).collect()
}

pub(super) struct SensorReader;

impl SensorReader {
    pub(super) fn new() -> Self {
        Self
    }

    pub(super) fn read(&mut self) -> Option<Sensors> {
        Some(sensors(Path::new("/sys")))
    }
}

/// Everyone may read these. The power of the processor is only for the administrator.
fn sensors(root: &Path) -> Sensors {
    let mut celsius: Option<f64> = None;
    let monitors = root.join("class/hwmon");
    for monitor in names(&monitors) {
        let folder = monitors.join(monitor);
        if !["coretemp", "k10temp", "zenpower"].contains(&text(folder.join("name")).as_str()) {
            continue;
        }
        for file in names(&folder) {
            if !numbered(&file, "temp", "_input") {
                continue;
            }
            // The whole processor and not one of its cores.
            let label = text(folder.join(file.replace("_input", "_label")));
            if label == "Tctl" || label == "Tdie" || numbered(&label, "Package id ", "") {
                let value = figure(folder.join(file), 1000.0);
                celsius = celsius.into_iter().chain(value).reduce(f64::max);
            }
        }
    }
    let processors = root.join("devices/system/cpu");
    let clocks: Vec<f64> = names(&processors)
        .iter()
        .filter(|name| numbered(name, "cpu", ""))
        .filter_map(|name| {
            let file = processors.join(name).join("cpufreq/scaling_cur_freq");
            figure(file, 1e6).filter(|clock| *clock > 0.0)
        })
        .collect();
    let gpus: Vec<_> = cards(root)
        .into_iter()
        .filter_map(|(id, folder)| {
            // Reading would wake it.
            if text(folder.join("power/runtime_status")) == "suspended" {
                return Some(AdapterSensors {
                    id,
                    asleep: true,
                    ..AdapterSensors::default()
                });
            }
            let monitors = folder.join("hwmon");
            let monitor = monitors.join(names(&monitors).first()?);
            let value = |name: &str, scale| figure(monitor.join(name), scale);
            let some = |value: Option<f64>| value.filter(|value| *value > 0.0);
            let watts = value("power1_average", 1e6).or_else(|| value("power1_input", 1e6));
            let sensors = AdapterSensors {
                id,
                asleep: false,
                celsius: value("temp1_input", 1000.0),
                megahertz: some(value("freq1_input", 1e6)),
                fan: some(value("fan1_input", 1.0)),
                watts,
            };
            let known = [
                sensors.celsius,
                sensors.megahertz,
                sensors.fan,
                sensors.watts,
            ];
            known.iter().any(Option::is_some).then_some(sensors)
        })
        .collect();
    let clock = clocks.iter().sum::<f64>() / clocks.len() as f64;
    Sensors {
        cpu_celsius: celsius,
        cpu_gigahertz: (!clocks.is_empty()).then_some(clock),
        gpu_celsius: gpus.iter().filter_map(|gpu| gpu.celsius).reduce(f64::max),
        gpus,
        ..Sensors::default()
    }
}

/// The vendor of a card, and its name when the list of all cards has it.
fn pci_name(vendor: &str, device: &str, list: &str) -> (Option<String>, Option<String>) {
    // A bracket has the name on the box. For a vendor it has other names too.
    let bracket = |name: &str| {
        let (_, rest) = name.split_once('[')?;
        Some(rest.split_once(']')?.0.to_owned())
    };
    let short = |name: &str| {
        if let Some(name) = bracket(name) {
            return name.split('/').next().unwrap_or_default().to_owned();
        }
        let ends = [
            " Inc.",
            " Corporation",
            " Corp.",
            " Co., Ltd.",
            " Ltd.",
            " Limited",
        ];
        let end = ends.iter().find_map(|end| name.strip_suffix(end));
        end.unwrap_or(name).trim_end_matches(',').to_owned()
    };
    let mut lines = list.lines().skip_while(|line| {
        let rest = line.strip_prefix(vendor);
        !rest.is_some_and(|rest| rest.starts_with("  "))
    });
    let Some(line) = lines.next() else {
        return (None, None);
    };
    let vendor = short(line[vendor.len()..].trim());
    let devices = lines
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .take_while(|line| line.starts_with('\t'));
    for line in devices {
        let name = line
            .strip_prefix('\t')
            .and_then(|line| line.strip_prefix(device));
        if let Some(name) = name.filter(|name| name.starts_with("  ")) {
            let name = name.trim();
            let name = bracket(name).unwrap_or_else(|| name.to_owned());
            let name = if name.starts_with(&vendor) {
                name
            } else {
                format!("{vendor} {name}")
            };
            return (Some(vendor), Some(name));
        }
    }
    (Some(vendor), None)
}

fn graphics() -> Vec<Adapter> {
    let lists = ["/usr/share/hwdata/pci.ids", "/usr/share/misc/pci.ids"];
    let list = lists.iter().find_map(|path| fs::read(path).ok());
    let list = String::from_utf8_lossy(&list.unwrap_or_default()).into_owned();
    let number = |path: PathBuf| text(path).trim_start_matches("0x").to_owned();
    let cards = cards(Path::new("/sys")).into_iter();
    let known = cards.filter_map(|(id, folder)| {
        let (vendor, device) = (number(folder.join("vendor")), number(folder.join("device")));
        if vendor.is_empty() || device.is_empty() {
            return None;
        }
        let (maker, name) = pci_name(&vendor, &device, &list);
        let name = name.unwrap_or_else(|| {
            let driver = fs::canonicalize(folder.join("driver")).ok();
            let driver = driver.and_then(|path| Some(path.file_name()?.to_str()?.to_owned()));
            let maker = maker.unwrap_or_else(|| format!("{vendor}:{device}"));
            driver.map_or(maker.clone(), |driver| format!("{maker} ({driver})"))
        });
        Some(Adapter {
            id,
            name,
            ..Adapter::default()
        })
    });
    known.collect()
}

pub(super) fn device() -> Device {
    let about = text("/proc/cpuinfo");
    let named = |key: &str| {
        about.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            (name.trim() == key).then(|| value.trim().to_owned())
        })
    };
    let uptime = text("/proc/uptime");
    let uptime = uptime.split(' ').next().and_then(|time| time.parse().ok());
    let storage = rustix::fs::statvfs(&home()).ok().map(|disk| {
        let block = disk.f_frsize as f64;
        [disk.f_blocks as f64 * block, disk.f_bavail as f64 * block]
    });
    Device {
        system: crate::this_system::release().0,
        kernel: Some(format!("Linux {}", text("/proc/sys/kernel/osrelease"))),
        processor: named("model name")
            .or_else(|| named("Model"))
            .unwrap_or_default(),
        gpus: Some(graphics()).filter(|gpus| !gpus.is_empty()),
        uptime: uptime.unwrap_or_default(),
        storage: storage.filter(|[total, _]| *total > 0.0),
        ..Device::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_desktop_file_names_the_program_it_starts() {
        let text = "[Desktop Action new]\nName=No\n[Desktop Entry]\nType=Application\n\
                    Name=Code\nName=Later\nIcon=code\nStartupWMClass=Code\n\
                    Exec=env A=1 \"/opt/my code/code\" --new %F\n";
        let entry = entry(text).unwrap();
        assert_eq!(entry.name, "Code");
        assert_eq!(entry.command.as_deref(), Some("/opt/my code/code"));
        assert_eq!(entry.window.as_deref(), Some("code"));
        assert!(super::entry("[Desktop Entry]\nType=Link\nName=a").is_none());
        let inside = "/usr/bin/flatpak run --branch=stable --command=gimp org.gimp.GIMP";
        assert_eq!(command(inside).as_deref(), Some("gimp"));
        assert_eq!(command("flatpak run org.gimp.GIMP"), None);
    }

    #[test]
    fn a_shared_runtime_names_no_app() {
        for key in [
            "python3.12",
            "node",
            "/usr/bin/python3",
            "bash",
            "/usr/lib/electron",
        ] {
            assert!(!names_an_app(key), "{key}");
        }
        for key in ["gimp", "/opt/app/node", "code", "/usr/bin/gimp"] {
            assert!(names_an_app(key), "{key}");
        }
    }

    #[test]
    fn a_card_is_called_as_on_its_box() {
        let list = "# list\n1002  Advanced Micro Devices, Inc. [AMD/ATI]\n\
                    \t73bf  Navi 21 [Radeon RX 6800]\n10de  NVIDIA Corporation\n\
                    # a note\n\t28e0  AD107M [GeForce RTX 4060 Max-Q]\n\t\t1043 1  Board\n\
                    8086  Intel Corporation\n";
        let name = |vendor, device| pci_name(vendor, device, list);
        assert_eq!(
            name("1002", "73bf").1.as_deref(),
            Some("AMD Radeon RX 6800")
        );
        let nvidia = Some("NVIDIA GeForce RTX 4060 Max-Q".to_owned());
        assert_eq!(name("10de", "28e0"), (Some("NVIDIA".into()), nvidia));
        assert_eq!(name("8086", "28e0"), (Some("Intel".into()), None));
        assert_eq!(name("ffff", "28e0"), (None, None));
    }

    #[test]
    fn the_sensors_of_the_whole_processor_count() {
        let root = tempfile::tempdir().unwrap();
        let write = |path: &str, text: &str| {
            let path = root.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        write("class/hwmon/hwmon0/name", "coretemp\n");
        write("class/hwmon/hwmon0/temp1_label", "Package id 0\n");
        write("class/hwmon/hwmon0/temp1_input", "51000\n");
        write("class/hwmon/hwmon0/temp2_label", "Core 0\n");
        write("class/hwmon/hwmon0/temp2_input", "90000\n");
        write("class/hwmon/hwmon1/name", "nvme\n");
        write("class/hwmon/hwmon1/temp1_input", "99000\n");
        write(
            "devices/system/cpu/cpu0/cpufreq/scaling_cur_freq",
            "3000000\n",
        );
        write(
            "devices/system/cpu/cpu1/cpufreq/scaling_cur_freq",
            "5000000\n",
        );
        write("devices/system/cpu/cpufreq/scaling_cur_freq", "1\n");
        let sensors = sensors(root.path());
        assert_eq!(sensors.cpu_celsius, Some(51.0));
        assert_eq!(sensors.cpu_gigahertz, Some(4.0));
        assert!(sensors.gpus.is_empty() && sensors.cpu_watts.is_none());
    }
}
