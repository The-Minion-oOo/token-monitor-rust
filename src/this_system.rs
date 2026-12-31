//! The operating system and processor of this computer, as Javis's app reports them to a Hub.

use std::sync::OnceLock;

/// Such as `win32-x64`.
pub(crate) fn platform() -> String {
    let system = match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        system => system,
    };
    let processor = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        processor => processor,
    };
    format!("{system}-{processor}")
}

/// The name and version of the operating system, such as "Windows 11" and "25H2".
pub(crate) fn os() -> &'static (String, String) {
    static OS: OnceLock<(String, String)> = OnceLock::new();
    OS.get_or_init(read)
}

#[cfg(windows)]
fn read() -> (String, String) {
    windows(registry_text)
}

/// The full name of the system for its own user, with the edition and the build where there are
/// such. This is more than a Hub hears.
#[cfg(desktop)]
pub(crate) fn release() -> (String, Option<String>) {
    let (name, version) = os();
    #[cfg(windows)]
    {
        // The product can still be called Windows 10 on Windows 11. Only its edition counts.
        let product = registry_text("ProductName").unwrap_or_default();
        let edition = edition(&product);
        let edition = Some(edition).filter(|edition| !name.ends_with(edition.as_str()));
        let build = registry_text("CurrentBuildNumber").map(|build| {
            let update = registry_number("UBR");
            update.map_or(build.clone(), |update| format!("{build}.{update}"))
        });
        let parts = [Some(name.clone()), edition, Some(version.clone())];
        let parts = parts.into_iter().flatten().filter(|part| !part.is_empty());
        (parts.collect::<Vec<_>>().join(" "), build)
    }
    #[cfg(not(windows))]
    (format!("{name} {version}").trim().to_owned(), None)
}

/// What is left of "Windows 10 Pro" without the name and the version.
#[cfg(any(windows, test))]
fn edition(product: &str) -> String {
    let mut words = product.split_whitespace().peekable();
    words.next_if_eq(&"Microsoft");
    if words.next_if_eq(&"Windows").is_some() {
        words.next_if_eq(&"Server");
        words.next_if(|word| word.starts_with(|first: char| first.is_ascii_digit()));
    }
    words.collect::<Vec<_>>().join(" ")
}

/// What the processor calls itself.
#[cfg(windows)]
pub(crate) fn processor() -> String {
    let key = windows_sys::w!(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0");
    text_under(key, "ProcessorNameString").unwrap_or_default()
}

/// Windows 11 still calls itself Windows 10 in the registry.
#[cfg(windows)]
fn windows(value: impl Fn(&str) -> Option<String>) -> (String, String) {
    let build = value("CurrentBuildNumber").or_else(|| value("CurrentBuild"));
    let build = build.and_then(|build| build.parse::<u32>().ok());
    let product = value("ProductName").unwrap_or_default();
    let mut words = product
        .split_whitespace()
        .skip_while(|word| *word != "Windows");
    let name = match (words.next(), words.next(), words.next()) {
        (Some(_), Some("Server"), Some(year)) => format!("Windows Server {year}"),
        (Some(_), Some("10"), _) if build >= Some(22_000) => "Windows 11".to_owned(),
        (Some(_), Some(version), _)
            if version.starts_with(|first: char| first.is_ascii_digit()) =>
        {
            format!("Windows {version}")
        }
        _ => "Windows".to_owned(),
    };
    let version = value("DisplayVersion").or_else(|| value("ReleaseId"));
    let version = version.or_else(|| build.map(|build| format!("build {build}")));
    (name, version.unwrap_or_default())
}

#[cfg(windows)]
const VERSION: windows_sys::core::PCWSTR =
    windows_sys::w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");

#[cfg(windows)]
fn registry_text(name: &str) -> Option<String> {
    text_under(VERSION, name)
}

#[cfg(windows)]
fn registry_number(name: &str) -> Option<u32> {
    use windows_sys::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW,
    };
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let (mut number, mut bytes) = (0_u32, size_of::<u32>() as u32);
    // SAFETY: Both names end with a zero, and there is room for the number.
    let read = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            VERSION,
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut number).cast(),
            &mut bytes,
        )
    };
    (read == windows_sys::Win32::Foundation::ERROR_SUCCESS).then_some(number)
}

#[cfg(windows)]
fn text_under(key: windows_sys::core::PCWSTR, name: &str) -> Option<String> {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let mut text = [0_u16; 128];
    let mut bytes = size_of_val(&text) as u32;
    // SAFETY: Both names end with a zero, and the size is the one of the buffer.
    let read = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key,
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            text.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    let text = String::from_utf16_lossy(&text);
    let text = text.split('\0').next().unwrap_or_default().trim();
    (read == ERROR_SUCCESS && !text.is_empty()).then(|| text.to_owned())
}

/// The start of a small system file.
#[cfg(not(windows))]
fn text(path: &str) -> Option<String> {
    use std::io::Read;
    let mut text = String::new();
    let file = std::fs::File::open(path).ok()?;
    file.take(64 * 1024).read_to_string(&mut text).ok()?;
    Some(text)
}

#[cfg(target_os = "macos")]
fn read() -> (String, String) {
    let versions = text("/System/Library/CoreServices/SystemVersion.plist").unwrap_or_default();
    (
        "macOS".to_owned(),
        mac_version(&versions).unwrap_or_default(),
    )
}

#[cfg(any(target_os = "macos", test))]
fn mac_version(versions: &str) -> Option<String> {
    let (_, value) = versions.split_once("<key>ProductVersion</key>")?;
    let (_, value) = value.split_once("<string>")?;
    let (version, _) = value.split_once("</string>")?;
    Some(version.trim().to_owned())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn read() -> (String, String) {
    let release = text("/etc/os-release").or_else(|| text("/usr/lib/os-release"));
    let kernel = text("/proc/sys/kernel/osrelease").unwrap_or_default();
    linux(&release.unwrap_or_default(), kernel.trim())
}

#[cfg(any(not(any(windows, target_os = "macos")), test))]
fn linux(release: &str, kernel: &str) -> (String, String) {
    let value = |key: &str| {
        let line = release
            .lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))?;
        let line = line.trim();
        let quoted = ['"', '\'']
            .into_iter()
            .find_map(|quote| line.strip_prefix(quote)?.strip_suffix(quote));
        let value = quoted.unwrap_or(line).trim();
        (!value.is_empty()).then(|| value.to_owned())
    };
    let name = value("NAME");
    // The full name can say more, such as "24.04.1 LTS".
    let pretty = name.as_ref().and_then(|name| {
        let pretty = value("PRETTY_NAME")?;
        let rest = pretty.strip_prefix(name.as_str())?.trim();
        (!rest.is_empty()).then(|| rest.to_owned())
    });
    let version = name.as_ref().and_then(|_| {
        pretty
            .or_else(|| value("VERSION_ID"))
            .or_else(|| value("VERSION"))
    });
    let version = version
        .or_else(|| (!kernel.is_empty()).then(|| format!("kernel {kernel}")))
        .unwrap_or_default();
    (name.unwrap_or_else(|| "Linux".to_owned()), version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_computer_has_a_name_for_its_system_and_processor() {
        let platform = platform();
        let (system, processor) = platform.split_once('-').unwrap();
        assert!(!system.is_empty() && !processor.is_empty());
        assert!(!os().0.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn windows_is_named_by_its_build() {
        let named = |values: &[(&str, &str)]| {
            windows(|name| {
                let row = values.iter().find(|(key, _)| *key == name)?;
                Some(row.1.to_owned())
            })
        };
        let text = |name: &str, version: &str| (name.to_owned(), version.to_owned());
        let ten = ("ProductName", "Windows 10 Home");
        assert_eq!(
            named(&[
                ten,
                ("CurrentBuildNumber", "26200"),
                ("DisplayVersion", "25H2")
            ]),
            text("Windows 11", "25H2")
        );
        assert_eq!(
            named(&[ten, ("CurrentBuild", "19045"), ("ReleaseId", "2009")]),
            text("Windows 10", "2009")
        );
        let server = ("ProductName", "Microsoft Windows Server 2025 Standard");
        assert_eq!(
            named(&[server, ("CurrentBuildNumber", "26100")]),
            text("Windows Server 2025", "build 26100")
        );
        assert_eq!(named(&[]), text("Windows", ""));
    }

    #[test]
    fn the_edition_comes_without_the_version() {
        for (product, expected) in [
            ("Windows 10 Pro", "Pro"),
            ("Microsoft Windows Server 2025 Standard", "Standard"),
            ("Windows 11", ""),
            ("", ""),
        ] {
            assert_eq!(edition(product), expected);
        }
    }

    #[test]
    fn linux_and_macos_read_their_own_files() {
        let text = |name: &str, version: &str| (name.to_owned(), version.to_owned());
        let ubuntu = "PRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\nNAME=\"Ubuntu\"\nVERSION_ID=\"24.04\"\n";
        assert_eq!(linux(ubuntu, "6.8.0"), text("Ubuntu", "24.04.1 LTS"));
        let arch = "NAME='Arch Linux'\nPRETTY_NAME=\"Arch Linux\"\n";
        assert_eq!(linux(arch, "6.8.0"), text("Arch Linux", "kernel 6.8.0"));
        let alpine = "NAME=Alpine\nVERSION_ID=3.20.3\nPRETTY_NAME=\"Edge build\"\n";
        assert_eq!(linux(alpine, "6.8.0"), text("Alpine", "3.20.3"));
        assert_eq!(linux("", ""), text("Linux", ""));
        let mac = "<dict><key>ProductName</key><string>macOS</string>\n\
                   <key>ProductVersion</key>\n<string>15.6.1</string></dict>";
        assert_eq!(mac_version(mac).as_deref(), Some("15.6.1"));
        assert_eq!(mac_version("damaged"), None);
    }
}
