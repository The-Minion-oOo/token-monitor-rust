use std::env;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Shell::{FOLDERID_RoamingAppData, SHGetKnownFolderPath};

fn env_path(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn xdg_data(home: &Path) -> PathBuf {
    env::var("XDG_DATA_HOME")
        .ok()
        .filter(|p| !p.trim().is_empty())
        .map_or_else(|| home.join(".local/share"), PathBuf::from)
}

fn opencode_override() -> Option<PathBuf> {
    env::var("OPENCODE_DB")
        .ok()
        .map(|p| PathBuf::from(p.trim()))
        .filter(|path| !path.as_os_str().is_empty())
}

pub(super) fn opencode_databases(home: &Path) -> Vec<PathBuf> {
    if let Some(path) = opencode_override().filter(|path| path.is_file()) {
        return vec![path];
    }
    let Ok(entries) = xdg_data(home).join("opencode").read_dir() else {
        return Vec::new();
    };
    let mut paths: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            let channel = name
                .strip_prefix("opencode-")
                .and_then(|name| name.strip_suffix(".db"));
            (name == "opencode.db"
                || channel.is_some_and(|part| {
                    !part.is_empty()
                        && part
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                }))
            .then(|| entry.path())
        })
        .collect();
    paths.sort();
    paths
}

fn roaming_app_data() -> Option<PathBuf> {
    let mut raw = std::ptr::null_mut();
    // The system returns a caller-owned, NUL-terminated UTF-16 path.
    let result = unsafe {
        SHGetKnownFolderPath(&FOLDERID_RoamingAppData, 0, std::ptr::null_mut(), &mut raw)
    };
    if raw.is_null() {
        return None;
    }
    let path = (result >= 0).then(|| unsafe {
        let len = (0..).take_while(|&index| *raw.add(index) != 0).count();
        PathBuf::from(std::ffi::OsString::from_wide(std::slice::from_raw_parts(
            raw, len,
        )))
    });
    unsafe { CoTaskMemFree(raw.cast()) };
    path
}

pub(super) fn watch_roots(home: &Path) -> Vec<PathBuf> {
    let xdg = xdg_data(home);
    let mut roots = vec![xdg.join("opencode")];
    if let Some(path) = opencode_override().and_then(|p| std::path::absolute(p).ok())
        && let Some(parent) = path.parent()
    {
        roots.push(parent.to_path_buf());
    }

    if let Some(path) = env::var("HERMES_HOME")
        .ok()
        .filter(|p| !p.trim().is_empty())
    {
        roots.push(PathBuf::from(path));
    } else {
        roots.extend([home.join(".hermes"), home.join("AppData/Local/hermes")]);
        roots.extend(env_path("LOCALAPPDATA").map(|p| p.join("hermes")));
    }

    if let Some(path) = env_path("GOOSE_PATH_ROOT").filter(|p| p.is_absolute()) {
        roots.push(path.join("data/sessions"));
    } else {
        let desktop = "Block/goose/data/sessions";
        if let Some(path) = env_path("APPDATA") {
            roots.push(path.join(desktop));
        } else {
            roots.push(home.join("AppData/Roaming").join(desktop));
            roots.extend(roaming_app_data().map(|p| p.join(desktop)));
        }
        roots.extend([
            xdg.join("goose/sessions"),
            home.join("Library/Application Support/goose/sessions"),
            home.join("Library/Application Support/Block/goose/sessions"),
            home.join(".local/share/Block/goose/sessions"),
        ]);
    }
    roots
        .into_iter()
        .filter_map(|p| std::path::absolute(p).ok())
        .collect()
}

pub(super) fn has_cursor_exports(root: PathBuf) -> io::Result<bool> {
    let mut folders = vec![root];
    while let Some(folder) = folders.pop() {
        let entries = match std::fs::read_dir(folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            if entry.file_type()?.is_dir() {
                if !name.eq_ignore_ascii_case("archive") {
                    folders.push(entry.path());
                }
            } else if name.to_str().is_some_and(|name| {
                name.starts_with("usage.")
                    && !name.starts_with("usage.backup")
                    && (name.ends_with(".json") || name.ends_with(".csv"))
            }) && entry.path().is_file()
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
