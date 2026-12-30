//! Names the builds with the desktop app, and gives the Windows app its icon, which Explorer and
//! the taskbar read from the exe.

use std::path::Path;
use std::{env, fs};

const SOURCE: &str = "scripts/packaging/token-monitor-rust.ico";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={SOURCE}");
    let target = |name| env::var(name).unwrap_or_default();
    let system = target("CARGO_CFG_TARGET_OS");
    println!("cargo:rustc-check-cfg=cfg(desktop)");
    println!("cargo:rustc-check-cfg=cfg(app)");
    if matches!(system.as_str(), "windows" | "macos")
        || (system == "linux" && env::var_os("CARGO_FEATURE_LINUX_DESKTOP").is_some())
    {
        println!("cargo:rustc-cfg=desktop");
        // The app with every page. macOS still has a smaller one of its own.
        if system != "macos" {
            println!("cargo:rustc-cfg=app");
        }
    }
    if system != "windows" || target("CARGO_CFG_TARGET_ENV") != "msvc" {
        return;
    }
    let icon = fs::read(SOURCE).expect("The icon file");
    let file = Path::new(&target("OUT_DIR")).join("icon.res");
    fs::write(&file, resources(&icon)).expect("The resource file");
    let file = file.display();
    println!("cargo:rustc-link-arg-bin=token-monitor-rust={file}");
}

/// The icon file as a compiled resource file, which the linker takes as it is.
fn resources(icon: &[u8]) -> Vec<u8> {
    const ICON: u16 = 3;
    const GROUP: u16 = 14;
    // Each file starts with an empty resource.
    let mut file = Vec::new();
    add(&mut file, 0, 0, &[]);
    let (head, rest) = icon.split_at(6);
    let mut group = head.to_vec();
    let entries = rest.as_chunks::<16>().0.iter().take(usize::from(head[4]));
    for (number, entry) in (1..).zip(entries) {
        let number_at = |at: usize| u32::from_le_bytes(entry[at..at + 4].try_into().unwrap());
        let start = number_at(12) as usize;
        add(
            &mut file,
            ICON,
            number,
            &icon[start..][..number_at(8) as usize],
        );
        // The group has the number of the picture in place of its position.
        group.extend_from_slice(&entry[..12]);
        group.extend(number.to_le_bytes());
    }
    add(&mut file, GROUP, 1, &group);
    file
}

fn add(file: &mut Vec<u8>, kind: u16, name: u16, data: &[u8]) {
    // Movable, pure and discardable in the neutral language, as rc.exe writes it.
    const FLAGS: u16 = 0x1030;
    file.extend((data.len() as u32).to_le_bytes());
    file.extend(32_u32.to_le_bytes());
    for id in [kind, name] {
        file.extend([0xffff, id].map(u16::to_le_bytes).concat());
    }
    let flags = if kind == 0 { 0 } else { FLAGS };
    file.extend([0, 0, flags, 0, 0, 0, 0, 0].map(u16::to_le_bytes).concat());
    file.extend(data);
    file.resize(file.len().next_multiple_of(4), 0);
}
