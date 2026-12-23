use super::Tool;
use crate::scanner_report::{CLAUDE_DESKTOP_SESSIONS, cc_mirror_projects, claude_desktop_roots};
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

pub(crate) fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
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

pub(super) fn watch_roots(home: &Path, catpaw: bool) -> Vec<PathBuf> {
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
    roots.extend(regional_roots(home, catpaw));
    roots.extend(cli_archive_roots(home, &xdg));
    roots.extend(claude_desktop_roots(home));
    roots
        .into_iter()
        .filter_map(|p| std::path::absolute(p).ok())
        .collect()
}

pub(crate) fn dsh_sessions(home: &Path) -> PathBuf {
    nonblank_path("DSH_HOME")
        .unwrap_or_else(|| home.join(".dsh"))
        .join("sessions")
}

pub(crate) fn reasonix_state(home: &Path) -> PathBuf {
    configured_reasonix_state(home).unwrap_or_else(|| {
        nonblank_path("APPDATA")
            .unwrap_or_else(|| home.join("AppData/Roaming"))
            .join("reasonix")
    })
}

fn configured_reasonix_state(home: &Path) -> Option<PathBuf> {
    ["REASONIX_STATE_HOME", "REASONIX_HOME"]
        .into_iter()
        .filter_map(|name| env::var(name).ok())
        .find_map(|value| {
            let expanded = expand_reasonix_path(&value);
            let path = expanded.trim();
            match path {
                "" => None,
                "~" => Some(home.to_owned()),
                path => path
                    .strip_prefix("~/")
                    .or_else(|| path.strip_prefix("~\\"))
                    .map(|relative| home.join(relative))
                    .or_else(|| std::path::absolute(path).ok()),
            }
        })
}

fn expand_reasonix_path(mut remaining: &str) -> String {
    let mut expanded = String::new();
    while let Some((prefix, expression)) = remaining.split_once("${") {
        let Some((expression, rest)) = expression.split_once('}') else {
            break;
        };
        expanded.push_str(prefix);
        let (name, default) = expression.split_once(":-").unwrap_or((expression, ""));
        let valid = !name.is_empty()
            && name.bytes().enumerate().all(|(index, byte)| {
                byte.is_ascii_alphabetic() || byte == b'_' || (index > 0 && byte.is_ascii_digit())
            });
        if valid {
            let value = env::var(name).ok().filter(|value| !value.is_empty());
            expanded.push_str(value.as_deref().unwrap_or(default));
        } else {
            expanded.push_str("${");
            expanded.push_str(expression);
            expanded.push('}');
        }
        remaining = rest;
    }
    expanded.push_str(remaining);
    expanded
}

fn cli_archive_roots(home: &Path, xdg: &Path) -> Vec<PathBuf> {
    let reasonix = reasonix_state(home);
    let appdata = home.join("AppData/Roaming");
    let mut roots = vec![
        home.join(".commandcode/projects"),
        home.join(".fx/sessions"),
        dsh_sessions(home),
        reasonix.join("stats"),
        reasonix.join("sessions"),
        reasonix.join("projects"),
    ];
    if configured_reasonix_state(home).is_none() {
        roots.extend(roaming_app_data().map(|roaming| roaming.join("reasonix/stats")));
    }
    for base in [xdg.to_path_buf(), appdata.clone()]
        .into_iter()
        .chain(env_path("APPDATA"))
    {
        let devin = base.join("devin/cli");
        roots.extend([
            devin.join("sessions"),
            devin.join("sessions.db"),
            devin.join("sessions.db-wal"),
        ]);
    }
    for base in [
        appdata,
        home.join(".config"),
        home.join("Library/Application Support"),
    ]
    .into_iter()
    .chain(env_path("APPDATA"))
    .chain(env_path("XDG_CONFIG_HOME"))
    {
        for app in ["Devin", "devin"] {
            let user = base.join(app).join("User");
            roots.extend([user.join("acp-events"), user.join("acp-messages")]);
        }
    }
    roots
}

pub(super) fn minimax_profile(name: &str) -> bool {
    [".minimax", ".mavis"].into_iter().any(|base| {
        name == base
            || name
                .strip_prefix(base)
                .and_then(|part| part.strip_prefix('-'))
                .is_some_and(|part| !part.is_empty())
    })
}

pub(super) fn extra_cli_roots(home: &Path) -> Vec<PathBuf> {
    let mut roots = vec![
        nonblank_path("VIBE_HOME")
            .unwrap_or_else(|| home.join(".vibe"))
            .join("logs/session"),
        nonblank_path("JCODE_HOME")
            .unwrap_or_else(|| home.join(".jcode"))
            .join("sessions"),
        home.join(".junie/sessions"),
        home.join(".opencodereview/sessions"),
    ];
    let headless = env_path("TOKSCALE_HEADLESS_DIR").map_or_else(
        || {
            vec![
                home.join(".config/tokscale/headless"),
                home.join("Library/Application Support/tokscale/headless"),
            ]
        },
        |root| vec![root],
    );
    roots.extend(headless.into_iter().map(|root| root.join("mcode")));

    if let Some(path) = ["MINIMAX_DATA_DIR", "MAVIS_DATA_DIR"]
        .into_iter()
        .find_map(|name| {
            env::var(name)
                .ok()
                .map(|path| path.trim().to_owned())
                .filter(|path| !path.is_empty())
        })
    {
        roots.push(PathBuf::from(path).join("v2/sessions"));
    } else {
        // These two anchors also let the watcher notice a new named profile.
        roots.extend([home.join(".minimax"), home.join(".mavis")]);
        roots.extend(
            std::fs::read_dir(home)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|entry| {
                    entry.file_name().to_str().is_some_and(minimax_profile) && entry.path().is_dir()
                })
                .map(|entry| entry.path()),
        );
    }
    roots.extend(prime_roots(home));
    roots.extend(cc_mirror_projects(home).map(|(_, projects)| projects));
    let mut roots = roots
        .into_iter()
        .filter_map(|path| std::path::absolute(path).ok())
        .collect::<Vec<_>>();
    roots.sort_unstable();
    roots.dedup();
    roots
}

fn prime_roots(home: &Path) -> Vec<PathBuf> {
    let env_sessions = env::var("PRIME_AGENT_SESSION_DIR")
        .ok()
        .or_else(|| env::var("PRIME_AGENT_CODING_AGENT_SESSION_DIR").ok())
        .filter(|path| !path.is_empty());
    if let Some(path) = env_sessions {
        return prime_session_and_artifacts(prime_path(&path, home)).into();
    }
    let agent = env::var("PRIME_AGENT_CODING_AGENT_DIR")
        .ok()
        .filter(|path| !path.is_empty())
        .map(|path| prime_path(&path, home))
        .unwrap_or_else(|| home.join(".prime/agent"));
    let cwd = env::current_dir().ok();
    let global = agent.join("settings.json");
    let project = cwd
        .as_ref()
        .map(|cwd| cwd.join(".prime/agent/settings.json"));
    let setting = project
        .as_deref()
        .and_then(prime_session_setting)
        .or_else(|| prime_session_setting(&global));
    let session_roots = match setting.flatten() {
        Some(path) if path.is_empty() => cwd
            .map(|cwd| [cwd.clone(), cwd.join("session-artifacts")])
            .unwrap_or_else(|| [agent.join("sessions"), agent.join("session-artifacts")]),
        Some(path) => prime_session_and_artifacts(prime_path(&path, home)),
        None => [agent.join("sessions"), agent.join("session-artifacts")],
    };
    session_roots
        .into_iter()
        .chain([global])
        .chain(project)
        .collect()
}

fn prime_session_setting(path: &Path) -> Option<Option<String>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(128 * 1024 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > 128 * 1024 {
        return None;
    }
    match serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()?
        .get("sessionDir")?
    {
        serde_json::Value::Null => Some(None),
        serde_json::Value::String(path) => Some(Some(path.clone())),
        _ => None,
    }
}

fn prime_path(path: &str, home: &Path) -> PathBuf {
    if path == "~" {
        home.to_owned()
    } else if let Some(path) = path.strip_prefix("~/") {
        home.join(path)
    } else {
        PathBuf::from(path)
    }
}

fn prime_session_and_artifacts(sessions: PathBuf) -> [PathBuf; 2] {
    let artifacts = sessions
        .parent()
        .unwrap_or_else(|| Path::new(""))
        .join("session-artifacts");
    [sessions, artifacts]
}

fn scanner_app_data(home: &Path) -> PathBuf {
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
    same_profile
        .then(roaming_app_data)
        .flatten()
        .unwrap_or_else(|| home.join("AppData/Roaming"))
}

fn desktop_roots(home: &Path, xdg: &Path) -> [PathBuf; 10] {
    let cherry = scanner_app_data(home).join("CherryStudio");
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

pub(super) fn buddy_roots(home: &Path) -> [(Tool, PathBuf); 3] {
    [
        (Tool::CodeBuddy, home.join(".codebuddy/projects")),
        (Tool::WorkBuddy, home.join(".workbuddy-ai/projects")),
        (Tool::WorkBuddy, home.join(".workbuddy/projects")),
    ]
}

pub(crate) fn codebuddy_extension_roots(home: &Path) -> impl Iterator<Item = PathBuf> {
    let local = nonblank_path("LOCALAPPDATA");
    let default = home.join("AppData/Local/CodeBuddyExtension/Data");
    let override_path = local
        .map(|local| local.join("CodeBuddyExtension/Data"))
        .filter(|path| path != &default);
    std::iter::once(default).chain(override_path)
}

fn regional_roots(home: &Path, catpaw: bool) -> Vec<PathBuf> {
    let qoder = nonblank_path("QODER_CONFIG_DIR")
        .unwrap_or_else(|| home.join(".qoder"))
        .join("projects");
    let qoder_cn = nonblank_path("TOKEN_MONITOR_QODER_CN_PROJECTS_PATH")
        .or_else(|| nonblank_path("QODERCN_CONFIG_DIR").map(|base| base.join("projects")))
        .unwrap_or_else(|| home.join(".qoder-cn/projects"));
    let mut roots = vec![
        qoder,
        qoder_cn,
        home.join(".zcode/projects"),
        home.join(".zcode/cli/db/db.sqlite"),
        home.join(".zcode/cli/db/db.sqlite-wal"),
    ];
    roots.extend(buddy_roots(home).map(|(_, path)| path));
    roots.extend(codebuddy_extension_roots(home));
    for base in [home.join(".workbuddy-ai"), home.join(".workbuddy")] {
        roots.extend([base.join("workbuddy.db"), base.join("workbuddy.db-wal")]);
    }
    for base in [home.join(".proma"), home.join(".proma-dev")] {
        roots.extend(
            [
                "agent-sessions",
                "sdk-config/sessions",
                "sdk-config/projects",
            ]
            .map(|name| base.join(name)),
        );
    }
    for base in [home.join("AppData/Roaming")]
        .into_iter()
        .chain(roaming_app_data())
    {
        roots.extend([base.join("CodeBuddy CN/logs"), base.join("Code/logs")]);
    }
    for base in [home.join("AppData/Local")]
        .into_iter()
        .chain(known_folder(&FOLDERID_LocalAppData))
    {
        let logs = base.join("CodeBuddyExtension/Logs");
        roots.extend([logs.join("CodeBuddyIDE"), logs.join("VSCode")]);
    }
    if catpaw {
        let data = scanner_app_data(home);
        roots.extend([data.join("catpaw-moon"), data.join("catpaw-overseas")]);
    }
    roots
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
    if root
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(minimax_profile)
    {
        if root.parent() == path.parent()
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(minimax_profile)
        {
            return true;
        }
        let Ok(relative) = path.strip_prefix(root) else {
            return false;
        };
        let sessions = Path::new("v2/sessions");
        return relative.starts_with(sessions) || sessions.starts_with(relative);
    }
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    if root.ends_with("Code/logs") || root.ends_with("CodeBuddy CN/logs") {
        return relative
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("log"))
            && relative
                .iter()
                .any(|part| part.eq_ignore_ascii_case("Tencent-Cloud.coding-copilot"));
    }
    if CLAUDE_DESKTOP_SESSIONS
        .iter()
        .any(|name| root.ends_with(Path::new("Claude").join(name)))
    {
        let mut parts = relative
            .iter()
            .skip_while(|part| *part != ".claude")
            .skip(1);
        return parts
            .next()
            .is_some_and(|part| part == "projects" || part == "transcripts");
    }
    if root.ends_with("catpaw-moon") || root.ends_with("catpaw-overseas") {
        return relative.components().count() == 1
            && relative
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.starts_with("catpaw-memory-")
                        && (name.ends_with(".db") || name.ends_with(".db-wal"))
                });
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use notify::{RecursiveMode, Watcher};
    use std::fs;

    #[test]
    fn cc_mirror_transcripts_are_watched_through_links() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let elsewhere = home.join("elsewhere");
        let logs = elsewhere.join("config/projects/generated");
        let own = home.join(".cc-mirror/own");
        fs::create_dir_all(&logs).unwrap();
        fs::create_dir_all(&own).unwrap();
        fs::write(elsewhere.join("variant.json"), "{}").unwrap();
        fs::write(own.join("variant.json"), r#"{"configDir": "~/named"}"#).unwrap();
        let link = home.join(".cc-mirror").join("linked");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([&link, &elsewhere])
            .output()
            .unwrap();
        assert!(made.status.success());

        let roots = extra_cli_roots(home);
        let watched = |path: &Path| roots.iter().any(|root| relevant_change(root, path));
        assert!(watched(&home.join("named/projects/p/session.jsonl")));
        assert!(!watched(&own.join("node_modules/package.json")));
        assert!(!watched(&link.join("config/history.jsonl")));

        let linked = link.join("config").join("projects");
        assert!(roots.contains(&linked), "{roots:?}");
        let (send, events) = std::sync::mpsc::channel();
        let mut watcher = notify::recommended_watcher(send).unwrap();
        watcher.watch(&linked, RecursiveMode::Recursive).unwrap();
        fs::write(logs.join("session.jsonl"), "{}\n").unwrap();
        let event = events.recv_timeout(std::time::Duration::from_secs(10));
        assert!(
            event
                .unwrap()
                .unwrap()
                .paths
                .iter()
                .any(|path| watched(path))
        );
    }

    #[test]
    fn claude_desktop_changes_count_only_where_the_scanner_reads() {
        let home = Path::new("C:/generated");
        let roots = watch_roots(home, false);
        let relevant = |path: &str| {
            let path = home.join("AppData/Roaming/Claude").join(path);
            roots.iter().any(|root| relevant_change(root, &path))
        };
        for path in [
            "local-agent-mode-sessions/a/b/.claude/projects/p/session.jsonl",
            "claude-code-sessions/a/.claude/transcripts/session.jsonl",
            "IndexedDB/https_claude.ai_0.indexeddb.leveldb/000003.log",
            "IndexedDB/https_claude.ai_0.indexeddb.blob/1/00/1",
        ] {
            assert!(relevant(path), "{path}");
        }
        for path in [
            "claude-code-sessions/a/b/local_1.json",
            "claude-code-sessions/a/.claude/settings.json",
            "IndexedDB/another-site.indexeddb.leveldb/000003.log",
            "Preferences",
            "logs/main.log",
        ] {
            assert!(!relevant(path), "{path}");
        }
    }
}
