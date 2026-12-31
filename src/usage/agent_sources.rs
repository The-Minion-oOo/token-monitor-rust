use super::wsl::{RunningDistributions, distribution_name};
use super::{Config, Tool};
use crate::transcripts::ordinary;
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf, Prefix};

const CONFIG_NAMES: [&str; 2] = ["omo.jsonc", "omo.json"];

/// OpenClaw and its earlier names.
const CLAWS: [&str; 4] = [".openclaw", ".clawdbot", ".moltbot", ".moldbot"];

#[derive(Default)]
pub(super) struct AgentRoots {
    pub(super) transcripts: Vec<(Tool, PathBuf)>,
    watches: BTreeSet<PathBuf>,
}

impl AgentRoots {
    pub(super) fn watch_paths(&self) -> impl Iterator<Item = PathBuf> + '_ {
        self.watches.iter().cloned()
    }
}

fn configured_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|path| !path.to_string_lossy().trim().is_empty())
        .and_then(|path| crate::platform::absolute(path).ok())
}

fn folders(path: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(path)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .metadata()
                .is_ok_and(|meta| meta.is_dir() && ordinary(&meta))
        })
        .map(|entry| entry.path())
}

/// The folders that don't depend on what the sessions name.
pub(super) fn fixed_roots(config: &Config) -> impl Iterator<Item = (Tool, PathBuf)> + '_ {
    let home = &config.scanner_home;
    let senpi = configured_path("SENPI_CODING_AGENT_DIR")
        .unwrap_or_else(|| home.join(".senpi/agent"))
        .join("sessions");
    let native = home.join(".omo/agent/sessions");
    let extra = configured_path("SENPI_CODING_AGENT_SESSION_DIR");
    let configured = config.extra_roots.get(&Tool::Senpi).into_iter().flatten();
    let senpi = [senpi, native]
        .into_iter()
        .chain(extra)
        .chain(configured.flat_map(|root| [root.clone(), root.join("sessions")]));
    let claws = CLAWS.map(|name| (Tool::OpenClaw, home.join(name).join("agents")));
    [
        (Tool::Pi, home.join(".pi/agent/sessions")),
        (Tool::Omp, home.join(".omp/agent/sessions")),
    ]
    .into_iter()
    .chain(senpi.map(|root| (Tool::Senpi, root)))
    .chain(claws)
}

pub(super) fn roots(config: &Config) -> AgentRoots {
    let home = &config.scanner_home;
    let memory = home.join(".omo/memory");
    let home_projects = home.join(".omo/agent/projects");
    let running = RunningDistributions::default();
    let fixed: BTreeSet<_> = fixed_roots(config)
        .filter(|(tool, root)| config.tracks(*tool) && running.reaches(root))
        .collect();
    let mut found = AgentRoots {
        watches: fixed.iter().map(|(_, root)| root.clone()).collect(),
        transcripts: fixed
            .iter()
            .filter(|(tool, _)| *tool != Tool::OpenClaw)
            .cloned()
            .collect(),
    };
    if !config.tracks(Tool::Senpi) {
        return found;
    }
    let senpi = |(tool, root): &(Tool, PathBuf)| (*tool == Tool::Senpi).then(|| root.clone());
    let roots: Vec<_> = fixed.iter().filter_map(senpi).collect();

    let mut projects = BTreeSet::from([home.to_owned()]);
    projects.extend(std::env::current_dir().ok());
    for folder in roots.iter().flat_map(|root| folders(root)) {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
                && let Some(header) = pi_header(&path, 8192, 1)
                && let Some(cwd) = header["cwd"]
                    .as_str()
                    .map(PathBuf::from)
                    .filter(|cwd| cwd.is_absolute() && running.reaches(cwd))
            {
                projects.insert(cwd);
            }
        }
    }
    let inherited = task_state(home).flatten();
    let mut children = BTreeSet::new();
    for project in projects {
        let directory = match task_state(&project) {
            // The user wrote the one at home. Any other can come with a cloned project.
            Some(dir) => dir.filter(|dir| project == *home || nearby(&running, &project, dir)),
            None => inherited.clone(),
        }
        .unwrap_or_else(|| project.join(".omo/senpi-task"));
        children.insert(directory.join("children"));
        found
            .watches
            .extend(CONFIG_NAMES.map(|name| project.join(".omo").join(name)));
    }
    children.extend(folders(&home_projects).map(|root| root.join("senpi-task/children")));
    children.insert(memory);
    found.watches.extend(children.iter().cloned());
    found.watches.insert(home_projects);
    let children = children.into_iter().map(|root| (Tool::Senpi, root));
    found.transcripts.extend(children);
    found
}

/// Whether a folder that a project names is on a drive of this PC or on the share of the project.
/// Opening any other share would tell its server who the user is.
fn nearby(running: &RunningDistributions, project: &Path, folder: &Path) -> bool {
    match folder.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(_) | Prefix::VerbatimDisk(_) => true,
            _ if distribution_name(folder).is_some() => running.reaches(folder),
            Prefix::UNC(..) | Prefix::VerbatimUNC(..) => {
                project.components().next() == Some(Component::Prefix(prefix))
            }
            _ => false,
        },
        _ => true,
    }
}

// OmO lets a project replace the whole task block, including with an empty
// block that resets the inherited state directory to the project default.
fn task_state(project: &Path) -> Option<Option<PathBuf>> {
    for name in CONFIG_NAMES {
        let path = project.join(".omo").join(name);
        let mut contents = Vec::new();
        let Ok(file) = File::open(path) else { continue };
        if file
            .take(256 * 1024 + 1)
            .read_to_end(&mut contents)
            .is_err()
            || contents.len() > 256 * 1024
        {
            continue;
        }
        if let Some(config) = read_jsonc(&contents) {
            return config.get("task").map(|task| {
                task["state_dir"]
                    .as_str()
                    .map(PathBuf::from)
                    .filter(|dir| dir.is_absolute())
            });
        }
    }
    None
}

fn read_jsonc(input: &[u8]) -> Option<Value> {
    let input = input.strip_prefix(b"\xef\xbb\xbf").unwrap_or(input);
    let mut json = Vec::with_capacity(input.len());
    let mut bytes = input.iter().copied().peekable();
    let mut trailing_comma = None;
    while let Some(byte) = bytes.next() {
        match (byte, bytes.peek()) {
            (b'/', Some(b'/')) => {
                while bytes.next().is_some_and(|byte| byte != b'\n') {}
                json.push(b' ');
            }
            (b'/', Some(b'*')) => {
                bytes.next();
                loop {
                    if bytes.next()? == b'*' && bytes.peek() == Some(&b'/') {
                        bytes.next();
                        break;
                    }
                }
                json.push(b' ');
            }
            (b'"', _) => {
                trailing_comma = None;
                json.push(byte);
                loop {
                    let byte = bytes.next()?;
                    json.push(byte);
                    match byte {
                        b'\\' => json.push(bytes.next()?),
                        b'"' => break,
                        _ => (),
                    }
                }
            }
            (b'}' | b']', _) => {
                if let Some(index) = trailing_comma.take() {
                    json[index] = b' ';
                }
                json.push(byte);
            }
            _ => {
                if !byte.is_ascii_whitespace() {
                    trailing_comma = (byte == b',').then_some(json.len());
                }
                json.push(byte);
            }
        }
    }
    serde_json::from_slice(&json).ok()
}

pub(crate) fn pi_header(path: &Path, max_bytes: u64, max_lines: usize) -> Option<Value> {
    if !fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file() && ordinary(&meta)) {
        return None;
    }
    let file = File::open(path).ok()?;
    let mut bytes = BufReader::new(file.take(max_bytes));
    let mut line = Vec::new();
    for _ in 0..max_lines {
        line.clear();
        if bytes.read_until(b'\n', &mut line).ok()? == 0 {
            break;
        }
        let contents = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&line);
        if let Ok(header) = serde_json::from_slice::<Value>(contents)
            && header["type"] == "session"
        {
            return Some(header);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{RunningDistributions, nearby, read_jsonc};
    use serde_json::json;
    use std::path::Path;

    #[cfg(windows)]
    #[test]
    fn a_project_cannot_name_a_share_of_somebody_else() {
        let running = RunningDistributions::fixture(&["Ubuntu"]);
        let near =
            |project: &str, folder: &str| nearby(&running, Path::new(project), Path::new(folder));
        for folder in [
            r"D:\state",
            r"\\?\D:\state",
            r"\\wsl.localhost\Ubuntu\home\me",
        ] {
            assert!(near(r"C:\code\app", folder), "{folder}");
        }
        for folder in [
            r"\\server\share\state",
            "//server/share/state",
            r"\\?\UNC\server\share\state",
            r"\\.\pipe\state",
            r"\\?\GLOBALROOT\Device\Mup\server\share",
            r"\\wsl.localhost\Debian\home\me",
        ] {
            assert!(!near(r"C:\code\app", folder), "{folder}");
        }
        let project = r"\\nas\code\app";
        assert!(near(project, r"\\nas\code\state"));
        assert!(!near(project, r"\\nas\other\state"));
    }

    #[test]
    fn reads_omo_comments_and_trailing_commas_without_changing_strings() {
        let input = br#"{
            /* configuration */ "task": {
                "state_dir": "C:/workspace//state/*active*/", // folder
            },
        }"#;
        assert_eq!(
            read_jsonc(input),
            Some(json!({"task": {"state_dir": "C:/workspace//state/*active*/"}}))
        );
        assert_eq!(read_jsonc(b"{/* unclosed"), None);
    }
}
