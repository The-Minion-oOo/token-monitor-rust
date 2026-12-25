//! What Claude Desktop knows about its Code and Cowork sessions.
//!
//! It keeps a small file per session, linked to the transcript by the session's ID. Cowork works in
//! a folder of its own, so only this file has the project folders that were chosen for it.

use super::{Sources, clean_title, ordinary};
use crate::scanner_report::CLAUDE_DESKTOP_SESSIONS;
use crate::usage::{Config, Tool};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{self, DirEntry, Metadata};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const APP_FOLDERS: [&str; 3] = ["Library/Application Support", "AppData/Roaming", ".config"];
const FILE_LIMIT: u64 = 2 * 1024 * 1024;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Record {
    cli_session_id: Value,
    cwd: Value,
    title: Value,
    user_selected_folders: Value,
}

struct Entry {
    stamp: (Option<SystemTime>, u64),
    id: String,
    title: Option<String>,
    cowork: Option<Cowork>,
}

/// The folders of a Cowork session.
#[derive(Clone, Default)]
pub(crate) struct Cowork {
    /// Where Claude itself worked, if the file says so.
    pub(crate) output: Option<String>,
    /// The project folders that were chosen for it.
    pub(crate) selected: Vec<String>,
}

#[derive(Default)]
pub(super) struct Store {
    files: BTreeMap<PathBuf, Entry>,
}

impl Store {
    /// Reads the files that changed. One that can't be read keeps what it said before.
    pub(super) fn refresh(&mut self, config: &Config, cancelled: &impl Fn() -> bool) {
        let mut known = std::mem::take(&mut self.files);
        for (index, store) in CLAUDE_DESKTOP_SESSIONS.into_iter().enumerate() {
            let cowork = index == 0;
            let organisations = apps(config)
                .into_iter()
                .flat_map(|app| folders(&app.join(store)))
                .flat_map(|account| folders(&account));
            for organisation in organisations {
                for (file, meta) in children(&organisation) {
                    if cancelled() {
                        // The files that were not reached yet stay as they are.
                        known.append(&mut self.files);
                        self.files = known;
                        return;
                    }
                    let name = file.file_name();
                    if !meta.is_file() || !name.to_str().is_some_and(is_session) {
                        continue;
                    }
                    let path = file.path();
                    let stamp = (meta.modified().ok(), meta.len());
                    let before = known.remove(&path);
                    let entry = match before {
                        Some(entry) if entry.stamp == stamp => Some(entry),
                        before => read(&path, stamp, cowork).or(before),
                    };
                    if let Some(entry) = entry {
                        self.files.insert(path, entry);
                    }
                }
            }
        }
    }

    /// A Cowork title comes before the transcript's own. One from Code only fills a gap.
    pub(super) fn add_titles(&self, sources: &mut Sources) {
        for cowork in [true, false] {
            let entries = self.files.values();
            for entry in entries.filter(|entry| entry.cowork.is_some() == cowork) {
                if let Some(title) = &entry.title
                    && let Some(source) = sources.get_mut(&(Tool::Claude, entry.id.clone()))
                    && (cowork || source.title.is_none())
                {
                    source.title = Some(title.clone());
                }
            }
        }
    }

    pub(super) fn cowork(&self) -> impl Iterator<Item = (&str, &Cowork)> {
        let entries = self.files.values();
        entries.filter_map(|entry| Some((entry.id.as_str(), entry.cowork.as_ref()?)))
    }
}

fn is_session(name: &str) -> bool {
    name.strip_prefix("local_")
        .and_then(|name| name.strip_suffix(".json"))
        .is_some_and(|id| !id.is_empty())
}

/// The data folders of the app, with its other edition and the one from the Microsoft Store.
fn apps(config: &Config) -> Vec<PathBuf> {
    let home = &config.scanner_home;
    let mut apps: Vec<_> = APP_FOLDERS
        .iter()
        .flat_map(|folder| ["Claude", "Claude-3p"].map(|app| home.join(folder).join(app)))
        .collect();
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|path| !cfg!(test) && path.is_absolute())
        .unwrap_or_else(|| home.join("AppData/Local"));
    let publishers = folders(&local.join("Claude-Data")).filter(|path| {
        let name = path.file_name().and_then(OsStr::to_str);
        name.is_some_and(|name| name.starts_with("claude_"))
    });
    apps.extend(publishers);
    apps
}

/// What a folder holds, without links.
fn children(folder: &Path) -> impl Iterator<Item = (DirEntry, Metadata)> + use<> {
    fs::read_dir(folder)
        .into_iter()
        .flat_map(|entries| entries.flatten())
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            ordinary(&meta).then_some((entry, meta))
        })
}

fn folders(folder: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    children(folder).filter_map(|(entry, meta)| meta.is_dir().then(|| entry.path()))
}

fn read(path: &Path, stamp: (Option<SystemTime>, u64), cowork: bool) -> Option<Entry> {
    if stamp.1 > FILE_LIMIT {
        return None;
    }
    let record: Record = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let id = record.cli_session_id.as_str()?.trim();
    if id.is_empty() {
        return None;
    }
    let folder = |value: &Value| {
        let path = value.as_str()?.trim();
        let drive = matches!(path.as_bytes(), [drive, b':', b'/' | b'\\', ..]
            if drive.is_ascii_alphabetic());
        (drive || path.starts_with('/') || path.starts_with(r"\\")).then(|| path.to_owned())
    };
    let selected = record.user_selected_folders.as_array();
    let is_output = |path: &str| {
        let last = path
            .trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next();
        last.is_some_and(|last| last.eq_ignore_ascii_case("outputs"))
    };
    Some(Entry {
        stamp,
        id: id.to_owned(),
        title: record.title.as_str().and_then(clean_title),
        cowork: cowork.then(|| Cowork {
            output: record
                .cwd
                .as_str()
                .filter(|cwd| is_output(cwd))
                .map(str::to_owned),
            selected: selected.into_iter().flatten().filter_map(folder).collect(),
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcripts::SessionSource;
    use serde_json::json;

    #[test]
    fn cowork_names_its_sessions_and_code_only_fills_gaps() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let write = |app: &str, store: &str, name: &str, record: Value| {
            let folder = config.home.join(app).join(store).join("account/org");
            fs::create_dir_all(&folder).unwrap();
            let path = folder.join(name);
            fs::write(&path, record.to_string()).unwrap();
            path
        };
        let [cowork, code] = CLAUDE_DESKTOP_SESSIONS;
        let one = write(
            "AppData/Roaming/Claude",
            cowork,
            "local_1.json",
            json!({"cliSessionId":" one ","title":"  Harbor   plan ","cwd":r"C:\work\Outputs\",
                "userSelectedFolders":["relative", 4, " C:/projects/harbor ", "/srv/dock"]}),
        );
        write(
            "AppData/Local/Claude-Data/claude_fixture",
            code,
            "local_2.json",
            json!({"cliSessionId":"two","title":"From the app","cwd":r"C:\work\outputs"}),
        );
        write(
            "AppData/Roaming/Claude-3p",
            code,
            "local_3.json",
            json!({"cliSessionId":"three","title":"Not needed"}),
        );
        for (name, record) in [
            ("other.json", json!({"cliSessionId":"four","title":"No"})),
            ("local_.json", json!({"cliSessionId":"four","title":"No"})),
            ("local_5.json", json!({"title":"No"})),
        ] {
            write("AppData/Roaming/Claude", cowork, name, record);
        }
        let mut store = Store::default();
        let titles = |store: &Store| {
            let native = |id: &str, title: Option<&str>| {
                let title = title.map(str::to_owned);
                let source = SessionSource {
                    title,
                    ..SessionSource::default()
                };
                ((Tool::Claude, id.to_owned()), source)
            };
            let mut sources: Sources = [
                native("one", Some("Prompt title")),
                native("two", None),
                native("three", Some("Its own")),
                native("four", None),
            ]
            .into();
            store.add_titles(&mut sources);
            sources
                .into_iter()
                .map(|((_, id), source)| (id, source.title))
                .collect::<BTreeMap<_, _>>()
        };
        store.refresh(&config, &|| false);
        let named = titles(&store);
        assert_eq!(named["one"].as_deref(), Some("Harbor plan"));
        assert_eq!(named["two"].as_deref(), Some("From the app"));
        assert_eq!(named["three"].as_deref(), Some("Its own"));
        assert_eq!(named["four"], None);
        let found: Vec<_> = store.cowork().collect();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, "one");
        assert_eq!(found[0].1.selected, ["C:/projects/harbor", "/srv/dock"]);
        assert_eq!(found[0].1.output.as_deref(), Some(r"C:\work\Outputs\"));

        // A file that is being replaced keeps its title, and a deleted one loses it.
        fs::write(&one, "{").unwrap();
        store.refresh(&config, &|| false);
        assert_eq!(titles(&store)["one"].as_deref(), Some("Harbor plan"));
        store.refresh(&config, &|| true);
        assert_eq!(store.files.len(), 3);
        fs::remove_file(&one).unwrap();
        store.refresh(&config, &|| false);
        assert_eq!(titles(&store)["one"].as_deref(), Some("Prompt title"));
    }
}
