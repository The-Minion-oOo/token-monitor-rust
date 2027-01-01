use super::{
    DatabaseRevision, Operation, Room, Sources, Transcript, Turn, TurnParser, Turns, clean_title,
    finish_turns, model_name, ordinary, sqlite::Database,
};
use crate::usage::{Config, Session, Tokens, Tool};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::CStr;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

const LEGACY: &CStr = c"SELECT id, data, time_created, NULL FROM message WHERE session_id = ?1 ORDER BY time_created, id";
const CURRENT: &CStr =
    c"SELECT id, data, time_created, type FROM session_message WHERE session_id = ?1 ORDER BY seq";
const PARTS: &CStr =
    c"SELECT message_id, data FROM part WHERE session_id = ?1 ORDER BY time_created, id";

pub(super) fn add_sources(
    config: &Config,
    sessions: &[Session],
    sources: &mut Sources,
    cancelled: impl Fn() -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(2);
    let stop = || cancelled() || Instant::now() >= deadline;
    for path in config.opencode_databases() {
        if stop() {
            break;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() || !ordinary(&meta) {
            continue;
        }
        let Ok(path) = path.canonicalize() else {
            continue;
        };
        let Some(root) = path.parent() else { continue };
        let Some(db) = Database::open(&path) else {
            continue;
        };
        let wal = fs::metadata(super::sqlite::beside(&path, "-wal"))
            .ok()
            .map(|meta| (meta.modified().ok(), meta.len()));
        db.with_progress(&stop, || {
            let mut titles = [
                db.prepare(c"SELECT title FROM session_v2 WHERE id = ?1"),
                db.prepare(c"SELECT title FROM session WHERE id = ?1"),
            ];
            let mut parents = [
                db.prepare(c"SELECT parent_id FROM session_v2 WHERE id = ?1"),
                db.prepare(c"SELECT parent_id FROM session WHERE id = ?1"),
            ];
            let mut messages = [
                db.prepare(c"SELECT 1 FROM session_message WHERE session_id = ?1 LIMIT 1"),
                db.prepare(c"SELECT 1 FROM message WHERE session_id = ?1 LIMIT 1"),
            ];
            for session in sessions.iter().filter(|s| s.tool == Tool::OpenCode) {
                if stop() {
                    break;
                }
                let Some(source) = sources.get_mut(&(Tool::OpenCode, session.id.clone())) else {
                    continue;
                };
                if source.title.is_none() {
                    for stmt in titles.iter_mut().flatten() {
                        stmt.scan(&session.id, |row| {
                            source.title = row.text(0).and_then(clean_title);
                            false
                        });
                        if source.title.is_some() {
                            break;
                        }
                    }
                }
                for stmt in parents.iter_mut().flatten() {
                    if source.parent.is_some() {
                        break;
                    }
                    stmt.scan(&session.id, |row| {
                        let parent = row.text(0).map(str::trim);
                        let parent = parent.filter(|id| !id.is_empty() && *id != session.id);
                        source.parent = parent.map(str::to_owned);
                        false
                    });
                }
                if source.transcript.is_none()
                    && messages.iter_mut().flatten().any(|stmt| {
                        let mut found = false;
                        stmt.scan(&session.id, |_| {
                            found = true;
                            false
                        });
                        found
                    })
                {
                    source.transcript = Some(Transcript {
                        tool: Tool::OpenCode,
                        root: root.to_path_buf(),
                        path: path.clone(),
                        modified: meta.modified().ok(),
                        len: meta.len(),
                        backing: super::Backing::OpenCode(DatabaseRevision {
                            session: session.id.clone(),
                            tokens: session.tokens,
                            last_active_ms: session.last_active_ms,
                            wal,
                        }),
                    });
                }
            }
        });
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Prompt,
    Reply,
    Compaction,
    Other,
}

struct Message {
    id: String,
    kind: Kind,
    prompt: Option<String>,
    turn: Option<Turn>,
    parent: Option<String>,
    summary: bool,
    time: Option<DateTime<Utc>>,
}

impl Message {
    fn build(id: &str, role: &str, value: &Value, stored_ms: Option<i64>) -> Self {
        let kind = match role {
            "user" => Kind::Prompt,
            "assistant" => Kind::Reply,
            "compaction" => Kind::Compaction,
            _ => Kind::Other,
        };
        let time = value["time"]["created"]
            .as_i64()
            .or(stored_ms)
            .and_then(DateTime::from_timestamp_millis);
        let tokens = &value["tokens"];
        let cost = value["cost"]
            .as_f64()
            .filter(|cost| cost.is_finite() && *cost >= 0.0);
        let count = |value: &Value| value.as_u64().unwrap_or(0);
        let mut tools = Vec::new();
        for item in value["content"].as_array().into_iter().flatten() {
            if item["type"] == "tool"
                && let Some(name) = item["name"].as_str()
            {
                add_tool(&mut tools, name);
            }
        }
        let summary = value["summary"] == true;
        let turn = (kind == Kind::Reply
            || (kind == Kind::Compaction && (tokens.is_object() || cost.is_some())))
        .then(|| Turn {
            time,
            model: model_name(&value["modelID"]).or_else(|| model_name(&value["model"]["id"])),
            input: count(&tokens["input"]),
            output: count(&tokens["output"]),
            cache_read: count(&tokens["cache"]["read"]),
            cache_write: count(&tokens["cache"]["write"]),
            reasoning: count(&tokens["reasoning"]),
            reported_cost: cost,
            operation: (summary || kind == Kind::Compaction)
                .then_some(Operation::CompactionSummary),
            tools,
            ..Turn::default()
        });
        Self {
            id: id.to_owned(),
            kind,
            prompt: value["text"].as_str().and_then(preview),
            turn,
            parent: value["parentID"]
                .as_str()
                .filter(|id| id.len() <= 512)
                .map(str::to_owned),
            summary,
            time,
        }
    }

    fn push(self, parser: &mut TurnParser, turns: &mut Vec<Turn>) {
        if self.kind == Kind::Prompt {
            parser.next_prompt = Some(self.prompt.unwrap_or_default());
        } else if let Some(turn) = self.turn {
            parser.push_reply(turn, turns);
        }
    }
}

fn preview(text: &str) -> Option<String> {
    clean_title(&text[..text.floor_char_boundary(text.len().min(512))])
}

fn add_tool(tools: &mut Vec<String>, name: &str) {
    if tools.len() < 24
        && let Some(name) = preview(name)
        && !tools.contains(&name)
    {
        tools.push(name);
    }
}

fn messages(
    db: &Database,
    query: &CStr,
    key: &str,
    stop: &impl Fn(usize) -> bool,
) -> (Vec<Message>, bool) {
    let Some(mut stmt) = db.prepare(query) else {
        return (Vec::new(), true);
    };
    let mut messages = Vec::new();
    let mut valid = true;
    let complete = stmt.scan(key, |row| {
        if stop(messages.len()) {
            return false;
        }
        if let Some(id) = row.text(0).filter(|id| id.len() <= 512)
            && let Some(data) = row
                .text(1)
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
            && (data.is_object() || data.is_array())
        {
            let role = row
                .text(3)
                .or_else(|| data["role"].as_str())
                .unwrap_or_default();
            let time = row.text(2).and_then(|v| v.parse().ok());
            messages.push(Message::build(id, role, &data, time));
        } else {
            valid = false;
        }
        true
    });
    (messages, complete && valid)
}

#[derive(Default)]
struct Parts {
    prompt: String,
    tools: Vec<String>,
    compaction: bool,
    subtask: bool,
}

/// What the older messages are made of. Only prompts keep their text.
fn parts(
    db: &Database,
    key: &str,
    legacy: &[Message],
    stop: &impl Fn(usize) -> bool,
) -> (BTreeMap<String, Parts>, bool) {
    let prompts = legacy.iter().filter(|row| row.kind == Kind::Prompt);
    let prompts: BTreeSet<_> = prompts.map(|row| row.id.as_str()).collect();
    let Some(mut stmt) = db.prepare(PARTS) else {
        return (BTreeMap::new(), true);
    };
    let mut parts = BTreeMap::<String, Parts>::new();
    let mut count = 0;
    let complete = stmt.scan(key, |row| {
        if stop(parts.len().max(count / 10)) {
            return false;
        }
        count += 1;
        if let Some(id) = row.text(0).filter(|id| id.len() <= 512)
            && let Some(value) = row
                .text(1)
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
        {
            let entry = parts.entry(id.to_owned()).or_default();
            match value["type"].as_str() {
                Some("text") if entry.prompt.len() < 512 && prompts.contains(id) => {
                    if let Some(text) = value["text"].as_str() {
                        if !entry.prompt.is_empty() {
                            entry.prompt.push(' ');
                        }
                        entry
                            .prompt
                            .push_str(&text[..text.floor_char_boundary(text.len().min(512))]);
                    }
                }
                Some("tool") => {
                    if let Some(tool) = value["tool"].as_str() {
                        add_tool(&mut entry.tools, tool);
                    }
                }
                Some("compaction") => entry.compaction = true,
                Some("subtask") => entry.subtask = true,
                _ => {}
            }
        }
        true
    });
    (parts, complete)
}

fn reconcile(
    current: Vec<Message>,
    mut legacy: Vec<Message>,
    parts: &BTreeMap<String, Parts>,
) -> Vec<Message> {
    if current.is_empty() {
        legacy.sort_by(|a, b| (a.time, &a.id).cmp(&(b.time, &b.id)));
        for message in &mut legacy {
            if let Some(part) = parts.get(&message.id) {
                if message.kind == Kind::Prompt {
                    message.prompt = preview(&part.prompt);
                    // OpenCode asks for a compaction in a message of its own.
                    if part.compaction && message.prompt.is_none() {
                        message.kind = Kind::Other;
                    }
                }
                if let Some(turn) = &mut message.turn {
                    turn.tools.clone_from(&part.tools);
                }
            }
        }
        return legacy;
    }
    let positions: BTreeMap<_, _> = current
        .iter()
        .enumerate()
        .map(|(i, row)| (row.id.as_str(), i))
        .collect();
    let legacy_users: BTreeSet<_> = legacy
        .iter()
        .filter(|row| row.kind == Kind::Prompt)
        .map(|row| row.id.clone())
        .collect();
    let mut additions = BTreeMap::<usize, Vec<Message>>::new();
    let mut anchor = 0;
    for mut row in legacy {
        if let Some(index) = positions.get(row.id.as_str()) {
            anchor = index + 1;
            continue;
        }
        let Some(parent) = row.parent.as_deref() else {
            continue;
        };
        let Some(turn) = &mut row.turn else { continue };
        let current_compaction = positions
            .get(parent)
            .copied()
            .filter(|&i| current[i].kind == Kind::Compaction);
        let legacy_part = legacy_users
            .contains(parent)
            .then(|| parts.get(parent))
            .flatten();
        if let Some(child_parts) = parts.get(&row.id) {
            turn.tools.clone_from(&child_parts.tools);
        }
        let is_summary = row.summary
            && (current_compaction.is_some() || legacy_part.is_some_and(|p| p.compaction));
        let is_subtask =
            legacy_part.is_some_and(|p| p.subtask) && turn.tools.iter().any(|name| name == "task");
        if is_summary {
            if current_compaction.is_some_and(|i| current[i].turn.is_some()) {
                continue;
            }
            additions
                .entry(current_compaction.map_or(anchor, |i| i + 1))
                .or_default()
                .push(row);
        } else if is_subtask {
            additions.entry(anchor).or_default().push(row);
        }
    }
    let mut merged = additions.remove(&0).unwrap_or_default();
    for (index, row) in current.into_iter().enumerate() {
        merged.push(row);
        if let Some(extra) = additions.remove(&(index + 1)) {
            merged.extend(extra);
        }
    }
    merged
}

pub(super) fn read_turns(
    source: &Transcript,
    revision: &DatabaseRevision,
    cancelled: impl Fn() -> bool,
) -> Result<Turns, &'static str> {
    let path = source
        .checked_path()
        .map_err(|_| "OpenCode session database is unavailable.")?;
    if !Path::symlink_metadata(&path).is_ok_and(|meta| meta.is_file() && ordinary(&meta)) {
        return Err("OpenCode session database is unavailable.");
    }
    let db = Database::open(&path)
        .filter(Database::begin)
        .ok_or("Could not read the OpenCode database.")?;
    let room = Room::new();
    let stop = |replies: usize| cancelled() || room.is_full(replies);
    let session = revision.session.as_str();
    let (current, current_complete, legacy, legacy_complete, parts, parts_complete) = db
        .with_progress(&|| stop(0), || {
            let (current, current_complete) = messages(&db, CURRENT, session, &stop);
            let (legacy, legacy_complete) = if stop(0) {
                (Vec::new(), false)
            } else {
                messages(&db, LEGACY, session, &stop)
            };
            let (parts, parts_complete) = if legacy.is_empty() || stop(0) {
                (BTreeMap::new(), !stop(0))
            } else {
                parts(&db, session, &legacy, &stop)
            };
            (
                current,
                current_complete,
                legacy,
                legacy_complete,
                parts,
                parts_complete,
            )
        });
    room.check()?;
    let mut parser = TurnParser::default();
    let mut rows = Vec::new();
    for message in reconcile(current, legacy, &parts) {
        message.push(&mut parser, &mut rows);
    }
    let complete = current_complete && legacy_complete && parts_complete;
    if complete {
        reconcile_reasoning(&mut rows, revision.tokens);
    }
    Ok(finish_turns(rows, parser.prompts, complete, false))
}

fn reconcile_reasoning(rows: &mut [Turn], summary: Tokens) {
    let mut stored = [0_u128; 5];
    for row in rows.iter() {
        for (total, value) in stored.iter_mut().zip([
            row.input,
            row.output,
            row.cache_read,
            row.cache_write,
            row.reasoning,
        ]) {
            *total += u128::from(value);
        }
    }
    // OpenCode databases and the scanner can represent reasoning differently.
    // Keep the native turn buckets unless the scanner supplies the same disjoint buckets.
    if summary.reasoning > 0
        && stored
            == [
                summary.input,
                summary.output,
                summary.cache_read,
                summary.cache_write,
                summary.reasoning,
            ]
            .map(u128::from)
    {
        for row in rows {
            row.reasoning_separate = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcripts::{Backing, sqlite::write_fixture};

    fn read(statements: &[&str]) -> Turns {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap().join("opencode.db");
        write_fixture(&path, statements);
        let revision = DatabaseRevision {
            session: "ses_1".into(),
            tokens: Default::default(),
            last_active_ms: None,
            wal: None,
        };
        let source = Transcript {
            tool: Tool::OpenCode,
            root: path.parent().unwrap().to_owned(),
            path,
            modified: None,
            len: 0,
            backing: Backing::OpenCode(revision),
        };
        super::super::read_turns(&source, || false).unwrap()
    }

    type Outline<'a> = (Vec<(Option<&'a str>, usize)>, Vec<(Option<Operation>, u64)>);

    /// Each prompt with the number of its replies, and the kind and input of each row.
    fn outline(turns: &Turns) -> Outline<'_> {
        let groups = turns.groups.iter();
        let rows = turns.rows.iter();
        (
            groups
                .map(|group| (group.title.as_deref(), group.reply_count))
                .collect(),
            rows.map(|row| (row.operation, row.input)).collect(),
        )
    }

    #[test]
    fn a_compaction_is_not_a_reply() {
        let turns = read(&[
            "CREATE TABLE session_message (id TEXT, session_id TEXT, type TEXT, seq INTEGER, time_created INTEGER, data TEXT)",
            r#"INSERT INTO session_message VALUES
                ('m1','ses_1','user',1,1,'{"text":"Sort the shelves"}'),
                ('m2','ses_1','assistant',2,2,'{"tokens":{"input":10,"output":1}}'),
                ('m3','ses_1','compaction',3,3,'{"tokens":{"input":70,"output":7}}'),
                ('m4','ses_1','assistant',4,4,'{"tokens":{"input":20,"output":2}}')"#,
        ]);
        assert!(turns.complete);
        let summary = Some(Operation::CompactionSummary);
        assert_eq!(
            outline(&turns),
            (
                vec![(Some("Sort the shelves"), 2)],
                vec![(None, 10), (summary, 70), (None, 20)]
            )
        );
    }

    #[test]
    fn an_older_compaction_is_neither_a_prompt_nor_a_reply() {
        let turns = read(&[
            "CREATE TABLE message (id TEXT, session_id TEXT, time_created INTEGER, data TEXT)",
            "CREATE TABLE part (id TEXT, message_id TEXT, session_id TEXT, time_created INTEGER, data TEXT)",
            r#"INSERT INTO message VALUES
                ('m1','ses_1',1,'{"role":"user"}'),
                ('m2','ses_1',2,'{"role":"assistant","parentID":"m1","tokens":{"input":10}}'),
                ('m3','ses_1',3,'{"role":"user"}'),
                ('m4','ses_1',4,'{"role":"assistant","parentID":"m3","summary":true,"tokens":{"input":70}}')"#,
            r#"INSERT INTO part VALUES
                ('p1','m1','ses_1',1,'{"type":"text","text":"Sort the shelves"}'),
                ('p2','m3','ses_1',3,'{"type":"compaction","auto":true}')"#,
        ]);
        let summary = Some(Operation::CompactionSummary);
        assert_eq!(
            outline(&turns),
            (
                vec![(Some("Sort the shelves"), 1)],
                vec![(None, 10), (summary, 70)]
            )
        );
    }
}
