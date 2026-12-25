use super::{
    Backing, Sources, Transcript, Turn, TurnParser, Turns, buddy, clean_title, finish_turns,
    open_local, ordinary,
};
use crate::usage::{Config, Session, Tool, codebuddy_extension_roots};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};

fn dirs(path: &Path) -> impl Iterator<Item = PathBuf> + use<> {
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

fn read_json(path: &Path, root: &Path) -> Option<Value> {
    let path = path
        .canonicalize()
        .ok()
        .filter(|target| *target == path && target.starts_with(root))?;
    let mut bytes = Vec::new();
    open_local(&path)
        .ok()?
        .take(super::LINE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > super::LINE_LIMIT {
        return None;
    }
    serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).ok()
}

fn object(value: &Value) -> Option<Value> {
    match value {
        Value::Object(_) => Some(value.clone()),
        Value::String(text) => serde_json::from_str(text).ok(),
        _ => None,
    }
}

struct Message {
    trace: Option<String>,
    prompt: Option<String>,
    created_at: Option<DateTime<Utc>>,
}

fn messages(
    directory: &Path,
    root: &Path,
    cancelled: &impl Fn() -> bool,
) -> BTreeMap<String, Message> {
    let mut messages = BTreeMap::new();
    let folder = directory.join("messages");
    if !fs::symlink_metadata(&folder).is_ok_and(|meta| meta.is_dir() && ordinary(&meta)) {
        return messages;
    }
    for entry in fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .take(10_000)
    {
        if cancelled() {
            break;
        }
        let path = entry.path();
        if path
            .extension()
            .is_none_or(|ext| !ext.eq_ignore_ascii_case("json"))
            || !entry
                .metadata()
                .is_ok_and(|meta| meta.is_file() && ordinary(&meta))
        {
            continue;
        }
        let Some(record) = read_json(&path, root) else {
            continue;
        };
        let extra = object(&record["extra"]).unwrap_or_default();
        let Some(id) = record["id"]
            .as_str()
            .filter(|id| !id.trim().is_empty())
            .or_else(|| path.file_stem().and_then(|stem| stem.to_str()))
        else {
            continue;
        };
        let prompt = (record["role"] == "user")
            .then(|| {
                preview(&extra["sourceContentBlocks"])
                    .or_else(|| preview(&object(&record["message"])?["content"]))
            })
            .flatten();
        messages.insert(
            id.to_owned(),
            Message {
                trace: extra["traceId"]
                    .as_str()
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned),
                prompt,
                created_at: super::timestamp(&record["createdAt"]),
            },
        );
    }
    messages
}

fn preview(content: &Value) -> Option<String> {
    if let Some(text) = content.as_str() {
        return clean_title(&text[..text.floor_char_boundary(text.len().min(512))]);
    }
    let text = content
        .as_array()?
        .iter()
        .filter_map(|part| part.as_str().or_else(|| part["text"].as_str()))
        .map(|part| &part[..part.floor_char_boundary(part.len().min(512))])
        .take(32)
        .collect::<Vec<_>>()
        .join(" ");
    clean_title(&text)
}

/// The name of a conversation, which the index of its workspace keeps.
fn conversation_name(directory: &Path, root: &Path) -> Option<String> {
    let index = read_json(&directory.parent()?.join("index.json"), root)?;
    let id = directory.file_name()?.to_str()?;
    let list = index["conversations"].as_array()?;
    let own = list.iter().find(|entry| entry["id"] == id)?;
    own["name"].as_str().and_then(clean_title)
}

fn requests(index: &Value) -> impl Iterator<Item = &Value> {
    index["requests"].as_array().into_iter().flatten()
}

fn message_ids(request: &Value) -> impl Iterator<Item = &str> {
    request["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

fn message_revision(request: &Value, messages: &BTreeMap<String, Message>) -> u64 {
    let mut hash = DefaultHasher::new();
    for id in message_ids(request) {
        id.hash(&mut hash);
        if let Some(message) = messages.get(id) {
            message.prompt.hash(&mut hash);
            message.created_at.hash(&mut hash);
        }
    }
    hash.finish()
}

fn histories(base: &Path) -> Vec<PathBuf> {
    let mut matches = Vec::new();
    let mut pending = vec![(base.to_path_buf(), 0)];
    while let Some((directory, depth)) = pending.pop() {
        for path in dirs(&directory) {
            if path.file_name().is_some_and(|name| name == "history") {
                matches.push(path);
            } else if depth < 3 {
                pending.push((path, depth + 1));
            }
        }
    }
    matches
}

pub(super) fn add_sources(
    config: &Config,
    sessions: &[Session],
    sources: &mut Sources,
    cancelled: &impl Fn() -> bool,
) {
    let mut wanted: BTreeMap<_, _> = sessions
        .iter()
        .filter(|session| {
            session.tool == Tool::CodeBuddy
                && sources
                    .get(&(session.tool, session.id.clone()))
                    .is_some_and(|source| source.transcript.is_none())
        })
        .map(|session| (session.id.as_str(), session))
        .collect();
    if wanted.is_empty() {
        return;
    }
    for base in codebuddy_extension_roots(&config.scanner_home) {
        if !fs::symlink_metadata(&base).is_ok_and(|meta| meta.is_dir() && ordinary(&meta)) {
            continue;
        }
        let Ok(root) = base.canonicalize() else {
            continue;
        };
        for directory in histories(&root)
            .iter()
            .flat_map(|path| dirs(path))
            .flat_map(|path| dirs(&path))
        {
            if cancelled() || wanted.is_empty() {
                return;
            }
            let path = directory.join("index.json");
            let Some(index) = read_json(&path, &root) else {
                continue;
            };
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            let messages = messages(&directory, &root, cancelled);
            let mut name = None;
            for request in requests(&index) {
                for id in message_ids(request) {
                    let Some(message) = messages.get(id) else {
                        continue;
                    };
                    let trace = message.trace.as_deref().unwrap_or(id);
                    if let Some(session) = wanted.remove(trace)
                        && let Some(source) = sources.get_mut(&(Tool::CodeBuddy, trace.to_owned()))
                    {
                        let name = name.get_or_insert_with(|| conversation_name(&directory, &root));
                        source.title = name.clone().or_else(|| {
                            message_ids(request).find_map(|id| messages.get(id)?.prompt.clone())
                        });
                        source.transcript = Some(Transcript {
                            tool: Tool::CodeBuddy,
                            path: path.clone(),
                            root: root.clone(),
                            modified: meta.modified().ok(),
                            len: meta.len(),
                            backing: Backing::BuddyExtension {
                                trace: trace.to_owned(),
                                tokens: session.tokens,
                                last_active_ms: session.last_active_ms,
                                message_revision: message_revision(request, &messages),
                            },
                        });
                    }
                }
            }
        }
    }
}

pub(super) fn read_turns(
    source: &Transcript,
    trace: &str,
    cancelled: impl Fn() -> bool,
) -> Result<Turns, &'static str> {
    let index = read_json(&source.path, &source.root).ok_or("CodeBuddy request is unavailable.")?;
    let directory = source
        .path
        .parent()
        .ok_or("CodeBuddy request is unavailable.")?;
    let room = super::Room::new();
    let messages = messages(directory, &source.root, &|| cancelled() || room.is_full(0));
    room.check()?;
    let request = requests(&index)
        .find(|request| {
            message_ids(request).any(|id| {
                messages
                    .get(id)
                    .is_some_and(|message| message.trace.as_deref().unwrap_or(id) == trace)
            })
        })
        .ok_or("CodeBuddy request is unavailable.")?;
    let mut parser = TurnParser::default();
    let mut rows = Vec::new();
    parser.next_prompt = message_ids(request)
        .filter_map(|id| messages.get(id)?.prompt.clone())
        .last();
    let time = super::timestamp(&request["startedAt"]).or_else(|| {
        message_ids(request)
            .filter_map(|id| messages.get(id)?.created_at)
            .max()
    });
    let mut turn = buddy::usage_turn(&request["usage"]).unwrap_or(Turn {
        unavailable: true,
        ..Turn::default()
    });
    turn.time = time;
    parser.push_reply(turn, &mut rows);
    Ok(finish_turns(rows, parser.prompts, !cancelled(), false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcripts::SessionSource;
    use crate::usage::Tokens;
    use serde_json::json;

    #[test]
    fn a_request_is_named_after_its_conversation_or_its_prompt() {
        let folder = tempfile::tempdir().unwrap();
        let config = Config::fixture(folder.path());
        let workspace = config
            .home
            .join("AppData/Local/CodeBuddyExtension/Data/one/VSCode/two/history/shop");
        let write = |path: &str, value: Value| {
            let path = workspace.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, value.to_string()).unwrap();
        };
        write(
            "index.json",
            json!({"conversations":[{"id":"named","name":" Sort  shelves "},{"id":"unnamed","name":""}]}),
        );
        let ids = ["named", "unnamed"];
        for id in ids {
            write(
                &format!("{id}/index.json"),
                json!({"requests":[{"messages":[id]}]}),
            );
            let message = json!({"content":"First request"}).to_string();
            write(
                &format!("{id}/messages/{id}.json"),
                json!({"id":id,"role":"user","message":message}),
            );
        }
        let sessions = ids.map(|id| Session {
            tool: Tool::CodeBuddy,
            id: id.to_owned(),
            last_active_ms: None,
            tokens: Tokens::default(),
            models: Default::default(),
            projects: Default::default(),
            local_cost: Default::default(),
            native_total: None,
            recorded_calls: None,
            metadata: Default::default(),
        });
        let key = |id: &str| (Tool::CodeBuddy, id.to_owned());
        let mut sources: Sources = ids.map(|id| (key(id), SessionSource::default())).into();
        add_sources(&config, &sessions, &mut sources, &|| false);
        let titles = ids.map(|id| sources[&key(id)].title.as_deref());
        assert_eq!(titles, [Some("Sort shelves"), Some("First request")]);
    }
}
