//! What some tools keep about their sessions outside of the logs: titles, the session that
//! started a subagent, and how full the context window is.

use super::sqlite::{Statement, beside, read_store};
use super::{SessionSource, Sources, antigravity, clean_title, open_local, ordinary, t3};
use crate::session_activity::{Context, complete_lines, read_tail};
use crate::usage::wsl::RunningDistributions;
use crate::usage::{Config, Tool, session_stores, t3_databases};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::CString;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// The longest that one database is read. A test gets more, since a busy PC can take it all.
const READ_TIME: Duration = Duration::from_millis(if cfg!(test) { 25_000 } else { 250 });
/// Far more than an index or a note about one session needs.
const FILE_LIMIT: u64 = 16 * 1024 * 1024;
const HEADER_LIMIT: usize = 1024 * 1024;
/// How often a file is tried that can't be read, until it changes.
const MAX_TRIES: u8 = 4;
/// How old the last change of a folder is before its time can tell a new one.
const SETTLED: Duration = Duration::from_secs(2);

type Stamp = [Option<(Option<SystemTime>, u64)>; 2];
type Facts = BTreeMap<String, SessionSource>;

/// What was read from a file, until it changes.
struct Kept<T> {
    stamp: Stamp,
    asked: BTreeSet<String>,
    found: T,
}

/// The files of one kind that were read.
struct Files<T> {
    kept: BTreeMap<PathBuf, Kept<T>>,
    /// How often each file could not be read since it changed.
    failed: BTreeMap<PathBuf, (Stamp, u8)>,
    /// Something is worth another look.
    missed: bool,
}

impl<T> Default for Files<T> {
    fn default() -> Self {
        Self {
            kept: BTreeMap::new(),
            failed: BTreeMap::new(),
            missed: false,
        }
    }
}

/// The project folders of a tool, each with the time of its last change.
type Projects = Vec<(PathBuf, Option<SystemTime>)>;

#[derive(Default)]
pub(super) struct Stores {
    files: Files<Facts>,
    t3: Files<t3::Threads>,
    /// The folders of each session that was looked for.
    folders: BTreeMap<(Tool, String), Vec<PathBuf>>,
    /// Where they were looked for. A new session changes the time of its project.
    projects: BTreeMap<Tool, Projects>,
}

/// The file and the log next to it, where a database keeps what is new.
fn stamp(path: &Path) -> Stamp {
    [path.to_owned(), beside(path, "-wal")].map(|path| {
        let meta = fs::symlink_metadata(path).ok()?;
        (meta.is_file() && ordinary(&meta)).then(|| (meta.modified().ok(), meta.len()))
    })
}

impl<T> Files<T> {
    /// What a file says about these sessions. A file that can't be read now keeps what it said,
    /// and is tried again a few times until it changes.
    fn current(
        &mut self,
        path: &Path,
        ids: &BTreeSet<&str>,
        cancelled: &impl Fn() -> bool,
        read: impl FnOnce() -> Option<T>,
    ) -> Option<&T> {
        let stamp = stamp(path);
        if stamp[0].is_none() {
            self.kept.remove(path);
            self.failed.remove(path);
            return None;
        }
        let known = self.kept.get(path).is_some_and(|kept| {
            kept.stamp == stamp && ids.iter().all(|&id| kept.asked.contains(id))
        });
        let failed = self.failed.get(path);
        let tries = failed.map_or(0, |(old, tries)| if *old == stamp { *tries } else { 0 });
        if !known && tries < MAX_TRIES {
            if cancelled() {
                self.missed = true;
            } else if let Some(found) = read() {
                let asked = ids.iter().map(|&id| id.to_owned()).collect();
                let kept = Kept {
                    stamp,
                    asked,
                    found,
                };
                self.kept.insert(path.to_owned(), kept);
                self.failed.remove(path);
            } else {
                self.missed |= tries + 1 < MAX_TRIES;
                self.failed.insert(path.to_owned(), (stamp, tries + 1));
            }
        }
        self.kept.get(path).map(|kept| &kept.found)
    }

    /// Whether everything was read, or won't be until it changes.
    fn complete(&mut self) -> bool {
        !std::mem::take(&mut self.missed)
    }
}

impl Stores {
    /// Adds what the tracked tools say about these sessions, and with `contexts` also how full
    /// their context windows are. Returns false when another look can find more.
    pub(super) fn add(
        &mut self,
        config: &Config,
        sources: &mut Sources,
        contexts: bool,
        running: &RunningDistributions,
        cancelled: &impl Fn() -> bool,
    ) -> bool {
        let mut wanted = BTreeMap::<Tool, BTreeSet<&str>>::new();
        for (tool, id) in sources.keys().filter(|(tool, _)| config.tracks(*tool)) {
            wanted.entry(*tool).or_default().insert(id);
        }
        let only_contexts = |tool| matches!(tool, Tool::WorkBuddy | Tool::CatPaw);
        wanted.retain(|tool, _| contexts || !only_contexts(*tool));
        let mut found = Vec::new();
        let mut roots = BTreeMap::<Tool, Vec<PathBuf>>::new();
        let mut stores = session_stores(config);
        if wanted.contains_key(&Tool::Antigravity) {
            let folders = config.antigravity_conversations(running).into_iter();
            let lists = folders.map(|folder| folder.with_file_name(antigravity::LIST));
            stores.extend(lists.map(|path| (Tool::Antigravity, path)));
        }
        for (tool, path) in stores {
            let Some(ids) = wanted.get(&tool).filter(|_| running.reaches(&path)) else {
                continue;
            };
            match tool {
                Tool::Grok | Tool::Kimi => roots.entry(tool).or_default().push(path),
                Tool::CatPaw => {
                    for (path, prefix) in catpaw_databases(&path) {
                        let ids = ids.iter().filter_map(|id| id.strip_prefix(&prefix));
                        let ids: BTreeSet<_> = ids.collect();
                        if ids.is_empty() {
                            continue;
                        }
                        let facts = self.facts(tool, &path, &ids, cancelled);
                        let facts = facts.into_iter().flatten();
                        found.extend(
                            facts.map(|(id, fact)| ((tool, format!("{prefix}{id}")), fact.clone())),
                        );
                    }
                }
                _ => {
                    let facts = self.facts(tool, &path, ids, cancelled);
                    let facts = facts.into_iter().flatten();
                    found.extend(facts.map(|(id, fact)| ((tool, id.clone()), fact.clone())));
                }
            }
        }
        for (tool, roots) in roots {
            let (name, read): (_, fn(&Path) -> Option<SessionSource>) = match tool {
                Tool::Grok => ("summary.json", grok_summary),
                _ => ("state.json", kimi_state),
            };
            for (id, path) in self.session_files(tool, &roots, &wanted[&tool], name, cancelled) {
                let ids = BTreeSet::from([id.as_str()]);
                let read = || Some(Facts::from([(id.clone(), read(&path)?)]));
                let facts = self.files.current(&path, &ids, cancelled, read);
                let Some(mut fact) = facts.and_then(|facts| facts.get(&id)).cloned() else {
                    continue;
                };
                let window = fact.context.take().filter(|_| contexts);
                if contexts && tool == Tool::Grok {
                    fact.context = self.grok_context(&path, window, cancelled);
                }
                found.push(((tool, id), fact));
            }
        }
        for (key, fact) in found {
            if let Some(source) = sources.get_mut(&key) {
                source.title = source.title.take().or(fact.title);
                source.parent = source.parent.take().or(fact.parent);
                source.context = source.context.or(fact.context);
                source.ended = source.ended.or(fact.ended);
            }
        }
        #[cfg(windows)]
        if config.scan_wsl && !config.hides_titles() {
            self.add_wsl_titles(config, sources, cancelled);
        }
        self.files.complete()
    }

    #[cfg(windows)]
    fn add_wsl_titles(
        &mut self,
        config: &Config,
        sources: &mut Sources,
        cancelled: &impl Fn() -> bool,
    ) {
        let mut wanted = BTreeMap::<Tool, BTreeSet<&str>>::new();
        for ((tool, id), source) in sources.iter() {
            if source.title.is_none() && config.tracks(*tool) {
                wanted.entry(*tool).or_default().insert(id);
            }
        }
        let mut titles = BTreeMap::<(Tool, String), Option<String>>::new();
        config.wsl_sources.with_title_databases(
            |tool| wanted.contains_key(&tool),
            cancelled,
            |tool, path| {
                let facts = self
                    .facts(tool, path, &wanted[&tool], cancelled)
                    .into_iter()
                    .flatten();
                for (id, fact) in facts {
                    if let Some(title) = &fact.title {
                        titles
                            .entry((tool, id.clone()))
                            .and_modify(|known| {
                                if known.as_ref() != Some(title) {
                                    *known = None;
                                }
                            })
                            .or_insert_with(|| Some(title.clone()));
                    }
                }
            },
        );
        for (key, title) in titles {
            if let Some(source) = sources.get_mut(&key) {
                source.title = title;
            }
        }
    }

    /// Adds what T3 Code says about the sessions it runs in other tools, like [`Self::add`].
    pub(super) fn add_t3(
        &mut self,
        config: &Config,
        sources: &mut Sources,
        running: &RunningDistributions,
        cancelled: &impl Fn() -> bool,
    ) -> bool {
        let mut stores = Vec::new();
        for path in t3_databases(&config.scanner_home).filter(|path| running.reaches(path)) {
            let stop = stop(cancelled);
            let read = || t3::Threads::read(&path, &stop);
            let found = self.t3.current(&path, &BTreeSet::new(), cancelled, read);
            if found.is_some() {
                stores.push(path);
            }
        }
        let stores: Vec<_> = stores
            .iter()
            .map(|path| &self.t3.kept[path].found)
            .collect();
        if !stores.is_empty() {
            t3::add(&stores, config, sources);
        }
        self.t3.complete()
    }

    fn facts(
        &mut self,
        tool: Tool,
        path: &Path,
        ids: &BTreeSet<&str>,
        cancelled: &impl Fn() -> bool,
    ) -> Option<&Facts> {
        let read = || match tool {
            Tool::Droid => droid_index(path, ids),
            _ => database(tool, path, ids, stop(cancelled)),
        };
        self.files.current(path, ids, cancelled, read)
    }

    /// The file with this name in the folder of each session, which is in a folder for its
    /// project. With two of them nothing says which one is right.
    fn session_files(
        &mut self,
        tool: Tool,
        roots: &[PathBuf],
        ids: &BTreeSet<&str>,
        name: &str,
        cancelled: &impl Fn() -> bool,
    ) -> Vec<(String, PathBuf)> {
        let key = |id: &str| (tool, id.to_owned());
        let known = |id: &&str| self.folders.get(&key(id));
        let projects = || {
            let roots = roots.iter().filter_map(|root| root.canonicalize().ok());
            let roots: BTreeSet<_> = roots.collect();
            let projects = roots.iter().flat_map(|root| folders(root));
            let changed = |path: &PathBuf| fs::metadata(path).ok()?.modified().ok();
            let dated = projects.map(|path| {
                let changed = changed(&path);
                (path, changed)
            });
            dated.collect::<Projects>()
        };
        let missing = ids.iter().any(|id| known(id).is_none_or(Vec::is_empty));
        let projects = missing.then(projects).filter(|projects| {
            ids.iter().any(|id| known(id).is_none()) || self.projects.get(&tool) != Some(projects)
        });
        if let Some(projects) = projects {
            let mut found = BTreeMap::<&str, Vec<PathBuf>>::new();
            for (project, _) in &projects {
                if cancelled() {
                    self.files.missed = true;
                    return Vec::new();
                }
                for folder in folders(project) {
                    let id = folder.file_name().and_then(|name| name.to_str());
                    if let Some(&id) = id.and_then(|id| ids.get(id)) {
                        found.entry(id).or_default().push(folder);
                    }
                }
            }
            for &id in ids {
                let folders = found.remove(id).unwrap_or_default();
                self.folders.insert(key(id), folders);
            }
            // Another change in the same moment can leave the time of a folder as it is.
            let settled = |(_, changed): &(PathBuf, Option<SystemTime>)| {
                changed.is_some_and(|at| at.elapsed().is_ok_and(|age| age >= SETTLED))
            };
            if projects.iter().all(settled) {
                self.projects.insert(tool, projects);
            } else {
                self.projects.remove(&tool);
            }
        }
        let file = |&id: &&str| {
            let files = self.folders[&key(id)]
                .iter()
                .map(|folder| folder.join(name));
            let mut files = files.filter(|path| stamp(path)[0].is_some());
            match (files.next(), files.next()) {
                (Some(path), None) => Some((id.to_owned(), path)),
                _ => None,
            }
        };
        ids.iter().filter_map(file).collect()
    }

    /// Grok writes the size of its context into a log, and now and then into a note.
    /// `summary` only has the window.
    fn grok_context(
        &mut self,
        summary: &Path,
        window: Option<Context>,
        cancelled: &impl Fn() -> bool,
    ) -> Option<Context> {
        let path = summary.with_file_name("updates.jsonl");
        let read = || {
            let file = open_local(&path).ok()?;
            let length = file.metadata().ok()?.len();
            let (bytes, partial) = read_tail(file, length).ok()?;
            let lines: Vec<_> = complete_lines(&bytes, partial).collect();
            let tokens = lines.into_iter().rev().find_map(|line| {
                let line: Value = serde_json::from_slice(line).ok()?;
                let update = &line["params"]["update"];
                let compacted = update["tokens_after"]
                    .as_u64()
                    .filter(|_| update["sessionUpdate"] == "auto_compact_completed");
                let total = line["params"]["_meta"]["totalTokens"].as_u64();
                compacted.or(total.filter(|total| *total > 0))
            });
            let context = tokens.map(|tokens| Context { tokens, window: 0 });
            let source = SessionSource {
                context,
                ..SessionSource::default()
            };
            Some(Facts::from([(String::new(), source)]))
        };
        let facts = self.files.current(&path, &BTreeSet::new(), cancelled, read);
        let tokens = facts.and_then(|facts| Some(facts.get("")?.context?.tokens));
        if let (Some(tokens), Some(Context { window, .. })) = (tokens, window) {
            return Context::new(tokens, window);
        }
        // Nothing is left right after a compaction, whatever the older note says.
        if tokens == Some(0) {
            return None;
        }
        let signals: Value = read_json(&summary.with_file_name("signals.json"))?;
        let tokens = tokens.or(signals["contextTokensUsed"].as_u64())?;
        Context::new(tokens, signals["contextWindowTokens"].as_u64()?)
    }
}

/// Stops a read that takes too long.
fn stop(cancelled: &impl Fn() -> bool) -> impl Fn() -> bool {
    let deadline = Instant::now() + READ_TIME;
    move || cancelled() || Instant::now() >= deadline
}

fn folders(folder: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .filter(|entry| {
            let meta = entry.metadata();
            meta.is_ok_and(|meta| meta.is_dir() && ordinary(&meta))
        })
        .map(|entry| entry.path())
}

pub(super) fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let mut bytes = Vec::new();
    let file = open_local(path).ok()?;
    file.take(FILE_LIMIT + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= FILE_LIMIT).then(|| serde_json::from_slice(&bytes).ok())?
}

/// The context only has its window here.
fn grok_summary(path: &Path) -> Option<SessionSource> {
    let summary: Value = read_json(path)?;
    let id = summary["info"]["id"]
        .as_str()
        .map(str::trim)
        .unwrap_or_default();
    let own = id.is_empty() || path.parent()?.file_name()?.to_str() == Some(id);
    let window = summary["context_window"].as_u64().filter(|_| own);
    Some(SessionSource {
        title: summary["generated_title"]
            .as_str()
            .filter(|_| own)
            .and_then(clean_title),
        context: window.map(|window| Context { tokens: 0, window }),
        ..SessionSource::default()
    })
}

/// Until Kimi or the user names a session, its title is the prompt or a text for the model.
fn kimi_state(path: &Path) -> Option<SessionSource> {
    let state: Value = read_json(path)?;
    let named = match state["titleKind"].as_str().map(str::trim) {
        None | Some("") => state["isCustomTitle"] == true,
        Some(kind) => matches!(kind, "generated" | "custom"),
    };
    Some(SessionSource {
        title: state["title"]
            .as_str()
            .filter(|_| named)
            .and_then(clean_title),
        ..SessionSource::default()
    })
}

fn droid_index(path: &Path, ids: &BTreeSet<&str>) -> Option<Facts> {
    let mut index: Value = read_json(path)?;
    let entries = match index["entries"].take() {
        Value::Array(entries) => entries,
        Value::Object(entries) => entries.into_iter().map(|(_, entry)| entry).collect(),
        _ => Vec::new(),
    };
    let mut facts = Facts::new();
    for entry in entries {
        let id = ["id", "sessionId"].map(|name| entry[name].as_str().unwrap_or_default().trim());
        let id = id.into_iter().find(|id| !id.is_empty());
        if let Some(id) = id.filter(|id| ids.contains(id))
            && let Some(title) = entry["title"].as_str().and_then(clean_title)
        {
            facts
                .entry(id.to_owned())
                .or_default()
                .title
                .get_or_insert(title);
        }
    }
    Some(facts)
}

/// Looks each session up in a tool's database, reading only the columns that are needed.
fn database(
    tool: Tool,
    path: &Path,
    ids: &BTreeSet<&str>,
    stop: impl Fn() -> bool,
) -> Option<Facts> {
    if tool == Tool::Antigravity {
        let folder = path.parent().and_then(Path::file_name);
        let current = folder.is_none_or(|name| name != "antigravity-backup");
        return read_store(path, &antigravity::LIST_TABLES, stop, |db| {
            antigravity::listed(db, ids, current)
        });
    }
    #[cfg(windows)]
    if tool == Tool::OpenCode {
        return ["session_v2", "session"].into_iter().find_map(|table| {
            read_store(path, &[table], &stop, |db| {
                let mut query = db.prepare(
                    &CString::new(format!("SELECT title FROM {table} WHERE id = ?1")).ok()?,
                )?;
                let mut facts = Facts::new();
                for &id in ids {
                    if !query.scan(id, |row| {
                        if let Some(title) = row.text(0).and_then(clean_title) {
                            facts.entry(id.to_owned()).or_default().title = Some(title);
                        }
                        true
                    }) && !db.found_too_much()
                    {
                        return None;
                    }
                }
                (!facts.is_empty()).then_some(facts)
            })
        });
    }
    let (table, columns, rest): (&str, &[&str], _) = match tool {
        // Cursor keeps its sign-in in another table of this database.
        Tool::Cursor => ("composerHeaders", &["value"], "WHERE composerId = ?1"),
        Tool::Devin => ("sessions", &["title"], "WHERE id = ?1"),
        Tool::Zcode => (
            "session",
            &["title", "task_type", "parent_id"],
            "WHERE id = ?1",
        ),
        Tool::WorkBuddy => ("session_usage", &["used", "size"], "WHERE session_id = ?1"),
        Tool::CatPaw => (
            "ui_sdk_messages",
            &["payload"],
            "WHERE conversation_id = ?1 AND role = 'assistant' ORDER BY seq DESC LIMIT 20",
        ),
        _ => return None,
    };
    let read: fn(&Statement<'_>, &str) -> SessionSource = match tool {
        Tool::Cursor => cursor_header,
        Tool::Zcode => zcode_session,
        Tool::WorkBuddy => |row, _| {
            let count = |column| row.integer(column).and_then(|count| count.try_into().ok());
            SessionSource {
                context: count(0).and_then(|used| Context::new(used, count(1)?)),
                ..SessionSource::default()
            }
        },
        Tool::CatPaw => catpaw_message,
        _ => |row, _| SessionSource {
            title: row.text(0).and_then(clean_title),
            ..SessionSource::default()
        },
    };
    read_store(path, &[table], stop, |db| {
        let columns: Vec<_> = columns.iter().map(|name| db.column(table, name)).collect();
        let sql = format!("SELECT {} FROM {table} {rest}", columns.join(", "));
        let mut query = db.prepare(&CString::new(sql).ok()?)?;
        let mut facts = Facts::new();
        for &id in ids {
            let complete = query.scan(id, |row| {
                let fact = read(row, id);
                let known = facts.entry(id.to_owned()).or_default();
                known.title = known.title.take().or(fact.title);
                known.parent = known.parent.take().or(fact.parent);
                known.context = known.context.or(fact.context);
                true
            });
            // One value that is too large only leaves its own session out.
            if !complete && !db.found_too_much() {
                return None;
            }
        }
        Some(facts)
    })
}

fn cursor_header(row: &Statement<'_>, _: &str) -> SessionSource {
    #[derive(Deserialize)]
    struct Header {
        name: Option<String>,
    }
    let header = row.text(0).filter(|header| header.len() <= HEADER_LIMIT);
    let header = header.and_then(|header| serde_json::from_str(header).ok());
    SessionSource {
        title: header.and_then(|header: Header| clean_title(&header.name?)),
        ..SessionSource::default()
    }
}

/// A session that ZCode's user split off has a parent as well, but is a conversation of its own.
fn zcode_session(row: &Statement<'_>, id: &str) -> SessionSource {
    let started = matches!(row.text(1), Some("subagent_child" | "workflow_child"));
    let parent = row.text(2).map(str::trim).filter(|_| started);
    SessionSource {
        title: row.text(0).and_then(clean_title),
        parent: parent
            .filter(|parent| !parent.is_empty() && *parent != id)
            .map(str::to_owned),
        ..SessionSource::default()
    }
}

fn catpaw_message(row: &Statement<'_>, _: &str) -> SessionSource {
    // The rest of a message is its text, which isn't needed.
    #[derive(Deserialize)]
    struct Message {
        extra: Extra,
    }
    #[derive(Deserialize)]
    struct Extra {
        #[serde(rename = "contextInfo")]
        context: Value,
    }
    let message = row.text(0).and_then(|text| serde_json::from_str(text).ok());
    let context = message.and_then(|message: Message| {
        let context = message.extra.context;
        let parts = ["promptTokens", "cacheReadTokens", "cacheWriteTokens"];
        let tokens = parts.map(|part| context["usage"][part].as_u64().unwrap_or(0));
        let tokens = tokens.into_iter().fold(0, u64::saturating_add);
        Context::new(tokens, context["contextWindowTokens"].as_u64()?)
    });
    SessionSource {
        context,
        ..SessionSource::default()
    }
}

/// The databases in one of CatPaw's folders, each with how the scanner's IDs of its sessions
/// begin.
fn catpaw_databases(folder: &Path) -> Vec<(PathBuf, String)> {
    let native = |path: &Path| {
        let path = path.to_string_lossy();
        if cfg!(windows) {
            path.replace('/', "\\")
        } else {
            path.into_owned()
        }
    };
    let short = |path: &Path| {
        let hash = Sha256::digest(native(path).as_bytes());
        let hash = hash.iter().take(6).map(|byte| format!("{byte:02x}"));
        hash.collect::<String>()
    };
    let (Some(support), Some(edition)) = (folder.parent(), folder.file_name()) else {
        return Vec::new();
    };
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .filter(|entry| {
            let name = entry.file_name();
            let scope = name.to_str().and_then(|name| {
                name.strip_prefix("catpaw-memory-")
                    .and_then(|name| name.strip_suffix(".db"))
            });
            scope.is_some_and(|scope| {
                let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"_-".contains(&byte);
                !scope.is_empty() && scope != "anon" && scope.bytes().all(plain)
            })
        })
        .map(|entry| {
            let path = folder.join(entry.file_name());
            let edition = edition.to_string_lossy();
            let prefix = format!("catpaw:{}:{edition}:{}:", short(support), short(&path));
            (path, prefix)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::ROAMING_FOLDER;
    use crate::transcripts::TitleCache;
    use crate::transcripts::sqlite::{Sqlite, write_fixture};
    use serde_json::json;

    fn write(path: &Path, text: impl ToString) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text.to_string()).unwrap();
    }

    fn database_at(path: &Path, statements: &[&str]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        write_fixture(path, statements);
    }

    fn home_scan(cache: &mut TitleCache, config: &Config, keys: &[(Tool, &str)]) -> Sources {
        let keys = keys.iter().map(|&(tool, id)| (tool, id.to_owned()));
        cache
            .scan_home(config, keys, &Default::default(), || false)
            .sources
    }

    fn titles(sources: &Sources) -> Vec<(Tool, &str, Option<&str>)> {
        let rows = sources.iter();
        rows.map(|((tool, id), source)| (*tool, id.as_str(), source.title.as_deref()))
            .collect()
    }

    fn cursor(config: &Config) -> PathBuf {
        let data = config.home.join(ROAMING_FOLDER);
        data.join("Cursor/User/globalStorage/state.vscdb")
    }

    /// The titles, and the sign-in that Cursor keeps in the same file.
    const CURSOR: [&str; 4] = [
        "CREATE TABLE ItemTable (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB)",
        r#"INSERT INTO ItemTable VALUES ('cursorAuth/accessToken', 'secret'),
           ('composer.composerHeaders', '{"allComposers":[{"composerId":"older","name":"Old name"}]}')"#,
        "CREATE TABLE composerHeaders (composerId TEXT PRIMARY KEY, value TEXT)",
        r#"INSERT INTO composerHeaders VALUES ('mine', '{"name":" Count\n shelves ","text":"private"}'),
           ('unnamed', '{"name":""}'), ('broken', '{'), ('unused', '{"name":"Not in the usage"}')"#,
    ];

    #[test]
    fn each_tool_names_its_sessions_in_its_own_store() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let home = &config.home;
        let grok = home.join(".grok/sessions");
        let summary = |id: &str, title: &str| json!({"info": {"id": id}, "generated_title": title});
        write(
            &grok.join("shop/g1/summary.json"),
            summary("g1", "Sort labels"),
        );
        write(
            &grok.join("shop/g2/summary.json"),
            summary("other", "Not mine"),
        );
        for project in ["shop", "docs"] {
            write(
                &grok.join(project).join("g3/summary.json"),
                summary("g3", "Which one"),
            );
        }
        let kimi = home.join(".kimi/sessions/shop");
        let state = |kind: &str| json!({"title": "Pack boxes", "titleKind": kind});
        write(&kimi.join("k1/state.json"), state("generated"));
        write(&kimi.join("k2/state.json"), state("replaceable"));
        let older = json!({"title": "Own name", "isCustomTitle": true});
        write(&kimi.join("k3/state.json"), older);
        let entry = |id: &str, name: &str| json!({"entries": [{(id): "d1", "title": name}]});
        let factory = home.join(".factory");
        write(
            &factory.join("cache/session-discovery-index.json"),
            entry("id", "New index"),
        );
        write(
            &factory.join("sessions-index.json"),
            entry("sessionId", "Old index"),
        );
        database_at(
            &home.join("AppData/Roaming/devin/cli/sessions.db"),
            &[
                "CREATE TABLE sessions (id TEXT PRIMARY KEY, title TEXT)",
                "INSERT INTO sessions VALUES ('lavender-flock', 'Water plants')",
            ],
        );
        database_at(
            &home.join(".zcode/cli/db/db.sqlite"),
            &[
                "CREATE TABLE session (id TEXT PRIMARY KEY, title TEXT, task_type TEXT, parent_id TEXT)",
                "INSERT INTO session VALUES ('z1', 'Main', 'interactive', NULL),
                 ('z2', 'Look around', 'subagent_child', 'z1'), ('z3', 'Split off', 'fork', 'z1')",
            ],
        );
        database_at(&cursor(&config), &CURSOR);
        let keys = [
            (Tool::Cursor, "broken"),
            (Tool::Cursor, "mine"),
            (Tool::Cursor, "older"),
            (Tool::Cursor, "unnamed"),
            (Tool::Droid, "d1"),
            (Tool::Kimi, "k1"),
            (Tool::Kimi, "k2"),
            (Tool::Kimi, "k3"),
            (Tool::Grok, "g1"),
            (Tool::Grok, "g2"),
            (Tool::Grok, "g3"),
            (Tool::Zcode, "z1"),
            (Tool::Zcode, "z2"),
            (Tool::Zcode, "z3"),
            (Tool::Devin, "lavender-flock"),
        ];
        let sources = home_scan(&mut TitleCache::default(), &config, &keys);
        let expected = [
            None,
            Some("Count shelves"),
            None,
            None,
            Some("New index"),
            Some("Pack boxes"),
            None,
            Some("Own name"),
            Some("Sort labels"),
            None,
            None,
            Some("Main"),
            Some("Look around"),
            Some("Split off"),
            Some("Water plants"),
        ];
        let expected = keys.iter().zip(expected);
        for (&(tool, id), title) in expected {
            let source = &sources[&(tool, id.to_owned())];
            assert_eq!(source.title.as_deref(), title, "{tool:?} {id}");
            let parent = (id == "z2").then_some("z1");
            assert_eq!(source.parent.as_deref(), parent, "{tool:?} {id}");
        }
        assert_eq!(sources.len(), keys.len());
    }

    #[test]
    fn a_store_is_only_opened_for_a_tracked_tool() {
        let root = tempfile::tempdir().unwrap();
        let mut config = Config::fixture(root.path());
        database_at(&cursor(&config), &CURSOR);
        config.untracked.insert(Tool::Cursor);
        let mut stores = Stores::default();
        let mut look = |config: &Config, tool| {
            let mut sources = Sources::from([((tool, "mine".to_owned()), Default::default())]);
            stores.add(config, &mut sources, true, &Default::default(), &|| false);
            (
                sources.into_values().next().unwrap().title,
                stores.files.kept.len(),
            )
        };
        assert_eq!(look(&config, Tool::Cursor), (None, 0));
        config.untracked.clear();
        // Without usage of Cursor there is nothing to look for either.
        assert_eq!(look(&config, Tool::Devin), (None, 0));
        assert_eq!(
            look(&config, Tool::Cursor),
            (Some("Count shelves".into()), 1)
        );
    }

    #[test]
    fn a_busy_store_keeps_its_last_titles_and_a_new_one_is_read_once_it_is_written() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let path = cursor(&config);
        database_at(&path, &CURSOR);
        let mut cache = TitleCache::default();
        let mut look = || {
            let sources = home_scan(&mut cache, &config, &[(Tool::Cursor, "mine")]);
            titles(&sources)[0].2.map(str::to_owned)
        };
        assert_eq!(look().as_deref(), Some("Count shelves"));
        let files = fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(files, 1, "a look leaves no file behind");
        let writer = Sqlite::open(&path, 2);
        writer.run("BEGIN EXCLUSIVE");
        writer.run(r#"UPDATE composerHeaders SET value = '{"name":"Renamed"}'"#);
        writer.run("CREATE TABLE more AS SELECT zeroblob(100000) AS padding");
        // Its journal says that it is not done.
        assert!(beside(&path, "-journal").exists());
        assert_eq!(look().as_deref(), Some("Count shelves"));
        writer.run("COMMIT");
        assert_eq!(look().as_deref(), Some("Renamed"));
    }

    #[test]
    fn a_store_that_cannot_be_read_is_tried_a_few_times_after_each_change() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let path = cursor(&config);
        database_at(&path, &CURSOR);
        let mut stores = Stores::default();
        let mut look = |cancelled: bool| {
            let mut sources =
                Sources::from([((Tool::Cursor, "mine".to_owned()), Default::default())]);
            let running = Default::default();
            let complete = stores.add(&config, &mut sources, true, &running, &|| cancelled);
            (sources.into_values().next().unwrap().title, complete)
        };
        // A look that comes too late doesn't count as a try.
        for _ in 0..=MAX_TRIES {
            assert_eq!(look(true), (None, false));
        }
        let title = Some("Count shelves".to_owned());
        assert_eq!(look(false), (title.clone(), true));
        for text in ["damaged", "damaged again"] {
            fs::write(&path, text).unwrap();
            for _ in 1..MAX_TRIES {
                assert_eq!(look(false), (title.clone(), false));
            }
            assert_eq!(look(false), (title.clone(), true));
            assert_eq!(look(false), (title.clone(), true));
        }
    }

    #[test]
    fn a_session_folder_that_comes_later_is_found() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let grok = config.home.join(".grok/sessions");
        fs::create_dir_all(grok.join("shop")).unwrap();
        let mut cache = TitleCache::default();
        let mut look = |id: &str| {
            let sources = home_scan(&mut cache, &config, &[(Tool::Grok, id)]);
            titles(&sources)[0].2.map(str::to_owned)
        };
        for (id, project) in [("g1", "shop"), ("g2", "new")] {
            assert_eq!(look(id), None);
            // The time of the project is the same after this, as with two changes in one moment.
            let project_folder = grok.join(project);
            let changed = fs::metadata(&project_folder).and_then(|found| found.modified());
            let summary = json!({"generated_title": id});
            write(&project_folder.join(id).join("summary.json"), summary);
            if let Ok(changed) = changed {
                let mut options = fs::File::options();
                options.read(true);
                // Windows only opens a folder with FILE_FLAG_BACKUP_SEMANTICS.
                #[cfg(windows)]
                std::os::windows::fs::OpenOptionsExt::custom_flags(
                    options.write(true),
                    0x0200_0000,
                );
                let folder = options.open(&project_folder).unwrap();
                folder.set_modified(changed).unwrap();
            }
            assert_eq!(look(id).as_deref(), Some(id));
        }
    }

    #[test]
    fn a_value_that_is_too_large_only_leaves_its_own_session_out() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let path = cursor(&config);
        database_at(&path, &CURSOR);
        Sqlite::open(&path, 2).run(
            "INSERT INTO composerHeaders (composerId, value) VALUES ('huge', zeroblob(17000000))",
        );
        let keys = [(Tool::Cursor, "huge"), (Tool::Cursor, "mine")];
        let sources = home_scan(&mut TitleCache::default(), &config, &keys);
        let found: Vec<_> = titles(&sources).iter().map(|found| found.2).collect();
        assert_eq!(found, [None, Some("Count shelves")]);
    }

    #[test]
    fn contexts_come_from_the_stores_too() {
        let root = tempfile::tempdir().unwrap();
        let mut config = Config::fixture(root.path());
        config.untracked.clear();
        let home = config.home.clone();
        let grok = home.join(".grok/sessions/shop");
        let total = |tokens: u64| json!({"params": {"_meta": {"totalTokens": tokens}}});
        let compacted = |tokens: u64| {
            let update = json!({"sessionUpdate": "auto_compact_completed", "tokens_after": tokens});
            json!({"params": {"update": update}})
        };
        let signals = json!({"contextTokensUsed": 700, "contextWindowTokens": 1000});
        for (id, log) in [
            ("log", format!("{}\n{}\n{{\n", compacted(5), total(400))),
            ("empty", format!("{}\n{}\n", total(400), compacted(0))),
            ("note", String::new()),
        ] {
            let window = if id == "log" {
                json!(2000)
            } else {
                json!(null)
            };
            let summary = json!({"generated_title": "Sort", "context_window": window});
            write(&grok.join(id).join("summary.json"), summary);
            write(&grok.join(id).join("updates.jsonl"), log);
            write(&grok.join(id).join("signals.json"), &signals);
        }
        for (folder, used) in [(".workbuddy-ai", 300), (".workbuddy", 100)] {
            let insert = format!("INSERT INTO session_usage VALUES ('w', {used}, 1000)");
            let table = "CREATE TABLE session_usage (session_id TEXT, used INTEGER, size INTEGER)";
            database_at(&home.join(folder).join("workbuddy.db"), &[table, &insert]);
        }
        let mut keys = vec![
            (Tool::Grok, "log".to_owned(), Some((400, 2000))),
            (Tool::Grok, "empty".to_owned(), None),
            (Tool::Grok, "note".to_owned(), Some((700, 1000))),
            (Tool::WorkBuddy, "w".to_owned(), Some((300, 1000))),
        ];
        // Linux has no CatPaw.
        if cfg!(not(target_os = "linux")) {
            let folder = home.join(ROAMING_FOLDER).join("catpaw-moon");
            let message = |tokens: u64| {
                let usage = json!({"promptTokens": tokens, "cacheReadTokens": 20});
                let context = json!({"usage": usage, "contextWindowTokens": 1000});
                json!({"text": "private", "extra": {"contextInfo": context}})
            };
            let insert = format!(
                "INSERT INTO ui_sdk_messages VALUES ('c', 'assistant', 1, '{}'),
                 ('c', 'assistant', 2, '{}'), ('c', 'assistant', 3, '{{}}'),
                 ('c', 'user', 4, '{}')",
                message(100),
                message(480),
                message(900)
            );
            let table = "CREATE TABLE ui_sdk_messages (conversation_id TEXT, role TEXT, seq INTEGER, payload TEXT)";
            for scope in ["work", "anon"] {
                let path = folder.join(format!("catpaw-memory-{scope}.db"));
                database_at(&path, &[table, &insert]);
            }
            let databases = catpaw_databases(&folder);
            let [(_, prefix)] = &databases[..] else {
                panic!("{databases:?}");
            };
            // The scanner writes both paths as the system does.
            let hash = |path: PathBuf| {
                let path = path.components().collect::<PathBuf>();
                let hash = Sha256::digest(path.to_str().unwrap().as_bytes());
                format!("{hash:x}")[..12].to_owned()
            };
            let support = hash(home.join(ROAMING_FOLDER));
            let database = hash(folder.join("catpaw-memory-work.db"));
            assert_eq!(*prefix, format!("catpaw:{support}:catpaw-moon:{database}:"));
            keys.push((Tool::CatPaw, format!("{prefix}c"), Some((500, 1000))));
        }
        let wanted: Vec<_> = keys
            .iter()
            .map(|(tool, id, _)| (*tool, id.as_str()))
            .collect();
        let mut cache = TitleCache::default();
        let sources = home_scan(&mut cache, &config, &wanted);
        for (tool, id, context) in &keys {
            let found = sources[&(*tool, id.clone())].context;
            let found = found.map(|found| (found.tokens, found.window));
            assert_eq!(found, *context, "{tool:?} {id}");
        }
        // The lists of all sessions don't show them, so nothing is read for it.
        let mut all: Sources = keys
            .into_iter()
            .map(|(tool, id, _)| ((tool, id), SessionSource::default()))
            .collect();
        let mut stores = Stores::default();
        stores.add(&config, &mut all, false, &Default::default(), &|| false);
        assert!(all.values().all(|source| source.context.is_none()));
    }
}
