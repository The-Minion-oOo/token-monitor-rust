use std::env;
use std::io::{self, Read};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_RoamingAppData, SHGetKnownFolderPath,
};

fn env_path(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn nonblank_path(key: &str) -> Option<PathBuf> {
    env::var(key)
        .ok()
        .filter(|path| !path.trim().is_empty())
        .map(PathBuf::from)
}

fn xdg_data(home: &Path) -> PathBuf {
    nonblank_path("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share"))
}

pub(super) fn amp_legacy(home: &Path) -> PathBuf {
    xdg_data(home).join("amp/threads")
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

pub(super) fn roaming_app_data() -> Option<PathBuf> {
    known_folder(&FOLDERID_RoamingAppData).or_else(|| env_path("APPDATA"))
}

fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    let mut raw = std::ptr::null_mut();
    // The system returns a caller-owned, NUL-terminated UTF-16 path.
    let result = unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut raw) };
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
    roots.extend(ide_roots(home, &xdg));
    roots.extend(cli_roots(home, &xdg));
    roots.extend(desktop_roots(home, &xdg));
    roots
        .into_iter()
        .filter_map(|p| std::path::absolute(p).ok())
        .collect()
}

fn desktop_roots(home: &Path, xdg: &Path) -> [PathBuf; 10] {
    // An isolated scanner home has its own AppData. The native profile can
    // have a roaming folder redirected to a different drive.
    let same_profile = known_folder(&FOLDERID_Profile).is_some_and(|profile| {
        home.as_os_str().eq_ignore_ascii_case(profile.as_os_str())
            || home.canonicalize().is_ok_and(|home| {
                profile
                    .canonicalize()
                    .is_ok_and(|profile| home.as_os_str().eq_ignore_ascii_case(profile.as_os_str()))
            })
    });
    let roaming = same_profile
        .then(roaming_app_data)
        .flatten()
        .unwrap_or_else(|| home.join("AppData/Roaming"));
    let cherry = roaming.join("CherryStudio");
    let lm_studio = nonblank_path("LM_STUDIO_HOME").unwrap_or_else(|| home.join(".lmstudio"));
    let unsloth =
        nonblank_path("UNSLOTH_STUDIO_HOME").unwrap_or_else(|| home.join(".unsloth/studio"));
    [
        cherry.join("Data/Agents/.claude/projects"),
        cherry.join(".claude/projects"),
        cherry.join("Data/cherrystudio.sqlite"),
        cherry.join("Data/cherrystudio.sqlite-wal"),
        lm_studio.join("server-logs"),
        xdg.join("mimocode"),
        home.join("Library/Application Support/orca/mimocode-hooks/shared/data"),
        xdg.join("muse/sessions"),
        unsloth.join("studio.db"),
        unsloth.join("studio.db-wal"),
    ]
}

fn cli_roots(home: &Path, xdg: &Path) -> Vec<PathBuf> {
    let gemini = nonblank_path("GEMINI_CLI_HOME").unwrap_or_else(|| home.join(".gemini"));
    let grok = nonblank_path("GROK_HOME").unwrap_or_else(|| home.join(".grok"));
    let kimi = nonblank_path("KIMI_CODE_HOME").unwrap_or_else(|| home.join(".kimi-code"));
    const WORK: &str = "daimon/runtime/kimi-code/home/sessions";
    let mut roots = vec![
        gemini.join("tmp"),
        xdg.join("amp/threads"),
        home.join(".factory/sessions"),
        home.join(".qwen/projects"),
        grok.join("sessions"),
        grok.join("logs/unified.jsonl"),
        home.join(".kimi/sessions"),
        kimi.join("sessions"),
        home.join("AppData/Roaming/kimi-desktop/daimon-share")
            .join(WORK),
    ];
    roots.extend(env_path("APPDATA").map(|path| path.join("kimi-desktop/daimon-storage.json")));
    roots
}

pub(super) fn kimi_work_root() -> Option<PathBuf> {
    let desktop = env_path("APPDATA")?.join("kimi-desktop");
    let share = read_kimi_share(&desktop.join("daimon-storage.json"))
        .unwrap_or_else(|| desktop.join("daimon-share"));
    std::path::absolute(share.join("daimon/runtime/kimi-code/home/sessions")).ok()
}

fn read_kimi_share(config: &Path) -> Option<PathBuf> {
    let mut bytes = Vec::new();
    std::fs::File::open(config)
        .ok()?
        .take(128 * 1024)
        .read_to_end(&mut bytes)
        .ok()?;
    let record: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let path = record.get("shareDir")?.as_str()?;
    (!path.trim().is_empty()).then(|| PathBuf::from(path))
}

fn ide_roots(home: &Path, xdg: &Path) -> Vec<PathBuf> {
    let roaming = env_path("APPDATA").unwrap_or_else(|| home.join("AppData/Roaming"));
    let local = env_path("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData/Local"));
    let vscode = [
        roaming.join("Code/User"),
        home.join("AppData/Roaming/Code/User"),
        home.join(".config/Code/User"),
        home.join("Library/Application Support/Code/User"),
    ];
    let mut roots = vec![
        home.join(".copilot/otel"),
        home.join(".copilot/session-state"),
        home.join(".kiro/sessions"),
        home.join(".gemini/antigravity/conversations"),
    ];
    for base in &vscode {
        roots.push(base.join("workspaceStorage"));
        roots.push(base.join("globalStorage/emptyWindowChatSessions"));
    }
    for base in vscode
        .into_iter()
        .map(|path| path.join("globalStorage"))
        .chain([home.join(".vscode-server/data/User/globalStorage")])
    {
        roots.extend([
            base.join("saoudrizwan.claude-dev/tasks"),
            base.join("kilocode.kilo-code/tasks"),
        ]);
    }
    let cline = nonblank_path("CLINE_SESSION_DATA_DIR")
        .or_else(|| nonblank_path("CLINE_DATA_DIR").map(|path| path.join("sessions")))
        .or_else(|| nonblank_path("CLINE_DIR").map(|path| path.join("data/sessions")))
        .unwrap_or_else(|| home.join(".cline/data/sessions"));
    roots.push(cline);
    let antigravity_cli = nonblank_path("GEMINI_CLI_HOME").unwrap_or_else(|| home.join(".gemini"));
    roots.push(antigravity_cli.join("antigravity-cli/conversations"));
    roots.extend(
        env::var("COPILOT_OTEL_FILE_EXPORTER_PATH")
            .ok()
            .map(|path| PathBuf::from(path.trim()))
            .filter(|path| !path.as_os_str().is_empty()),
    );
    let zed_xdg = xdg.join("zed/threads/threads.db");
    let zed_native = (!zed_xdg.is_file())
        .then(|| known_folder(&FOLDERID_LocalAppData))
        .flatten()
        .map(|root| root.join("Zed/threads/threads.db"));
    for path in [
        home.join(".copilot/data.db"),
        home.join(".copilot/session-store.db"),
        xdg.join("kilo/kilo.db"),
        zed_xdg,
        local.join("Zed/threads/threads.db"),
        home.join("Library/Application Support/Zed/threads/threads.db"),
        home.join(".local/share/kiro-cli/data.sqlite3"),
        home.join("Library/Application Support/kiro-cli/data.sqlite3"),
    ]
    .into_iter()
    .chain(zed_native)
    {
        let mut wal = path.as_os_str().to_os_string();
        wal.push("-wal");
        roots.extend([path, PathBuf::from(wal)]);
    }
    roots
}

pub(super) fn relevant_change(root: &Path, path: &Path) -> bool {
    if root.starts_with(path) {
        return true;
    }
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    if root.ends_with(".kiro/sessions") && relative.iter().next().is_some_and(|part| part != "cli")
    {
        let mut in_session = false;
        for part in relative.iter() {
            if in_session && part == "snapshots" {
                return false;
            }
            in_session = part.to_str().is_some_and(|name| name.starts_with("sess_"));
        }
    }
    if !root
        .file_name()
        .is_some_and(|name| name == "workspaceStorage")
    {
        return true;
    }
    let mut parts = relative.iter();
    parts
        .nth(1)
        .is_none_or(|part| part == "chatSessions" || part == "workspace.json")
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
