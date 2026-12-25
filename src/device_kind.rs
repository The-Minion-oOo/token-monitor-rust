//! What sort of computer a device is, as Javis's app detects it and sends it to a Hub.

use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Kind {
    /// Not known more exactly.
    #[default]
    Computer,
    Server,
    Cloud,
    Linux,
    Desktop,
    Laptop,
    Mini,
    Workstation,
}

impl Kind {
    pub(crate) const ALL: [Self; 8] = [
        Self::Computer,
        Self::Server,
        Self::Cloud,
        Self::Linux,
        Self::Desktop,
        Self::Laptop,
        Self::Mini,
        Self::Workstation,
    ];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Computer => "computer",
            Self::Server => "server",
            Self::Cloud => "cloud",
            Self::Linux => "linux",
            Self::Desktop => "desktop",
            Self::Laptop => "laptop",
            Self::Mini => "mini",
            Self::Workstation => "workstation",
        }
    }

    /// A computer for every kind this version doesn't know.
    pub(crate) fn from_id(id: &str) -> Self {
        let mut known = Self::ALL.into_iter();
        known.find(|kind| kind.id() == id).unwrap_or_default()
    }
}

/// This computer. The first call can take a moment on a Mac, so make it on a background thread.
pub(crate) fn host() -> Kind {
    static HOST: OnceLock<Kind> = OnceLock::new();
    *HOST.get_or_init(read)
}

/// From the types of its enclosures in the tables of the firmware.
#[cfg(any(not(target_os = "macos"), test))]
fn enclosure(types: &[u8]) -> Kind {
    let any = |wanted: &[u8]| types.iter().any(|kind| wanted.contains(kind));
    if any(&[8, 9, 10, 14, 30, 31, 32]) {
        Kind::Laptop
    } else if any(&[23, 28, 29]) {
        Kind::Server
    } else if any(&[3, 4, 5, 6, 7, 13, 15, 16, 24]) {
        Kind::Desktop
    } else {
        Kind::Computer
    }
}

#[cfg(windows)]
fn read() -> Kind {
    use windows_sys::Win32::System::SystemInformation::{GetSystemFirmwareTable, RSMB};
    // SAFETY: Without a buffer it only says how long the tables are.
    let size = unsafe { GetSystemFirmwareTable(RSMB, 0, std::ptr::null_mut(), 0) };
    let mut tables = vec![0_u8; size as usize];
    // SAFETY: The size is the one of the buffer.
    let read = unsafe { GetSystemFirmwareTable(RSMB, 0, tables.as_mut_ptr().cast(), size) };
    // It is longer than the buffer when the tables didn't fit, and zero when there are none.
    if read == 0 || read > size {
        return Kind::Computer;
    }
    enclosure(&enclosures(tables.get(8..).unwrap_or_default()))
}

/// The types of the enclosures in SMBIOS tables. Each table has its number, its length and its
/// fields, and then its texts, which end with two zeros.
#[cfg(any(windows, test))]
fn enclosures(mut tables: &[u8]) -> Vec<u8> {
    let mut found = Vec::new();
    while let [number, length, ..] = *tables {
        let length = usize::from(length);
        let Some(texts) = tables.get(length..).filter(|_| length >= 4) else {
            break;
        };
        // The highest bit says whether it has a lock.
        if number == 3
            && length > 5
            && let Some(kind) = tables.get(5)
        {
            found.push(kind & 0x7f);
        }
        let Some(end) = texts.windows(2).position(|pair| pair == [0, 0]) else {
            break;
        };
        tables = &texts[end + 2..];
    }
    found
}

#[cfg(target_os = "macos")]
fn read() -> Kind {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let mut command = Command::new("/usr/sbin/system_profiler");
    command
        .args(["SPHardwareDataType", "-json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let Ok(mut child) = command.spawn() else {
        return Kind::Computer;
    };
    // The answer is far smaller than what fits in the pipe.
    let end = Instant::now() + Duration::from_millis(2500);
    while matches!(child.try_wait(), Ok(None)) {
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            return Kind::Computer;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut answer = String::new();
    if let Some(output) = child.stdout.take() {
        let _ = output.take(256 * 1024).read_to_string(&mut answer);
    }
    mac(&answer)
}

/// The name of the model stays readable on Apple silicon, unlike its number.
#[cfg(any(target_os = "macos", test))]
fn mac(answer: &str) -> Kind {
    let answer: serde_json::Value = serde_json::from_str(answer).unwrap_or_default();
    let name = &answer["SPHardwareDataType"][0]["machine_name"];
    let name = name.as_str().unwrap_or_default();
    let known = [
        ("MacBook", Kind::Laptop),
        ("Mac mini", Kind::Mini),
        ("Mac Studio", Kind::Workstation),
        ("Mac Pro", Kind::Workstation),
        ("iMac", Kind::Desktop),
    ];
    let known = known.into_iter().find(|(part, _)| name.contains(part));
    known.map_or(Kind::Computer, |(_, kind)| kind)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn read() -> Kind {
    let text = |path| std::fs::read_to_string(path).unwrap_or_default();
    linux(
        &text("/proc/sys/kernel/osrelease"),
        &text("/sys/class/dmi/id/chassis_type"),
    )
}

/// WSL would only show the enclosure of Windows.
#[cfg(any(not(any(windows, target_os = "macos")), test))]
fn linux(kernel: &str, chassis: &str) -> Kind {
    let kernel = kernel.to_ascii_lowercase();
    if kernel.contains("microsoft") || kernel.contains("wsl") {
        return Kind::Linux;
    }
    let types: Vec<u8> = chassis.trim().parse().into_iter().collect();
    match enclosure(&types) {
        Kind::Computer => Kind::Linux,
        kind => kind,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_keeps_its_name_and_others_are_computers() {
        for kind in Kind::ALL {
            assert_eq!(Kind::from_id(kind.id()), kind);
        }
        for other in ["", "Laptop", "phone"] {
            assert_eq!(Kind::from_id(other), Kind::Computer);
        }
        assert_eq!(host(), host());
    }

    #[test]
    fn enclosures_are_found_between_other_tables() {
        // A table without texts, one with two, a laptop with a lock, and the end.
        let tables = [
            &[0, 4, 0, 0, 0, 0][..],
            &[1, 6, 1, 0, 9, 9, b'a', 0, b'b', 0, 0],
            &[3, 7, 2, 0, 1, 0x8a, 0, b'c', 0, 0],
            &[127, 4, 3, 0, 0, 0],
        ]
        .concat();
        assert_eq!(enclosures(&tables), [10]);
        // Broken tables end the search.
        for broken in [
            &[][..],
            &[3],
            &[3, 0, 0, 0],
            &[3, 9, 0, 0, 0, 10],
            &tables[..14],
        ] {
            assert!(enclosures(broken).is_empty(), "{broken:?}");
        }
        for (kind, types) in [
            (Kind::Laptop, &[3, 31][..]),
            (Kind::Server, &[23]),
            (Kind::Desktop, &[1, 3]),
            (Kind::Computer, &[1, 2]),
            (Kind::Computer, &[]),
        ] {
            assert_eq!(enclosure(types), kind);
        }
    }

    #[test]
    fn a_mac_says_its_model_and_linux_its_enclosure() {
        let model =
            |name: &str| format!(r#"{{"SPHardwareDataType":[{{"machine_name":"{name}"}}]}}"#);
        for (name, kind) in [
            ("MacBook Pro", Kind::Laptop),
            ("Mac mini", Kind::Mini),
            ("Mac Studio", Kind::Workstation),
            ("iMac", Kind::Desktop),
            ("Apple Virtual Machine 1", Kind::Computer),
        ] {
            assert_eq!(mac(&model(name)), kind, "{name}");
        }
        assert_eq!(mac("no answer"), Kind::Computer);
        assert_eq!(
            linux("6.6.87.2-microsoft-standard-WSL2", "10\n"),
            Kind::Linux
        );
        assert_eq!(linux("6.12.0-generic", "10\n"), Kind::Laptop);
        assert_eq!(linux("6.12.0-generic", "1\n"), Kind::Linux);
        assert_eq!(linux("6.12.0-generic", ""), Kind::Linux);
    }
}
