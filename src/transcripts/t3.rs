//! T3 Code runs the sessions of other tools. Its own databases know their titles, which of them
//! are subagents, and which ones wait for an answer.

use super::sqlite::{Database, Statement, read_store};
use super::stores::read_json;
use super::{Sources, clean_title, is_conversation_uuid, transcript_id};
use crate::platform::process_start;
use crate::session_activity::{Context, State};
use crate::usage::wsl::RunningDistributions;
use crate::usage::{Config, Tool, t3_databases};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::ffi::CString;
use std::path::Path;

/// The other tables hold messages, and the sign-ins of its own devices.
const TABLES: &[&str] = &[
    "orchestration_v2_projection_threads",
    "orchestration_v2_projection_provider_threads",
    "orchestration_v2_projection_nodes",
    "orchestration_v2_projection_subagents",
    "orchestration_v2_projection_runs",
    "orchestration_v2_projection_runtime_requests",
    "projection_threads",
    "provider_session_runtime",
];
const SESSION_LIMIT: usize = 256;

/// A tool and the ID it gave the session.
type Native = (Tool, String);

/// What one database says about the sessions that T3 Code runs.
#[derive(Default)]
pub(super) struct Threads {
    /// `None` for a thread without a name of its own. It has no older name either.
    titles: BTreeMap<Native, Option<String>>,
    /// From before T3 Code had its current database.
    older_titles: BTreeMap<Native, String>,
    contexts: BTreeMap<Native, Context>,
    parents: BTreeMap<Native, Native>,
}

struct Thread {
    title: Option<String>,
    deleted: bool,
    /// The node and the thread that started it as a subagent.
    started_by: Option<(String, String)>,
}

/// The session of a tool that a thread goes on in.
struct Provider {
    thread: String,
    native: Native,
    /// T3 Code is sure about the ID.
    strong: bool,
    context: Option<Context>,
}

fn tool(driver: &str) -> Option<Tool> {
    Some(match driver {
        "codex" => Tool::Codex,
        "claudeAgent" => Tool::Claude,
        "cursor" => Tool::Cursor,
        "opencode" => Tool::OpenCode,
        "grok" => Tool::Grok,
        "muse" => Tool::Muse,
        "antigravity" => Tool::Antigravity,
        "kiro" => Tool::Kiro,
        _ => return None,
    })
}

/// The ID of a session as T3 Code writes it.
pub(crate) fn native((tool, id): &(Tool, String)) -> Native {
    let id = transcript_id(*tool, id).trim();
    let any_case = matches!(tool, Tool::Codex | Tool::Claude) && is_conversation_uuid(id);
    let id = if any_case {
        id.to_ascii_lowercase()
    } else {
        id.to_owned()
    };
    (*tool, id)
}

/// The text of a column, if there is any.
fn text(row: &Statement<'_>, column: i32) -> Option<String> {
    let text = row.text(column).map(str::trim);
    text.filter(|text| !text.is_empty()).map(str::to_owned)
}

fn json(row: &Statement<'_>, column: i32) -> Value {
    let value = row
        .text(column)
        .and_then(|text| serde_json::from_str(text).ok());
    value.unwrap_or_default()
}

/// The provider of a node. Since December 2026 only the payload names it.
fn node_provider(row: &Statement<'_>, column: i32, payload: i32) -> Option<String> {
    text(row, column).or_else(|| {
        let payload = json(row, payload);
        let id = payload["providerThreadId"].as_str()?.trim();
        (!id.is_empty()).then(|| id.to_owned())
    })
}

fn title(row: &Statement<'_>, column: i32) -> Option<String> {
    row.text(column).and_then(clean_title).filter(|title| {
        !["new thread", "start a new conversation"].contains(&title.to_lowercase().as_str())
    })
}

/// Goes through every row of a query, with `NULL` for the columns an older version lacks.
/// Without a key the query takes none.
fn select(
    db: &Database,
    table: &str,
    columns: &[&str],
    rest: &str,
    key: Option<&str>,
    mut each: impl FnMut(&Statement<'_>),
) -> Option<()> {
    let columns: Vec<_> = columns.iter().map(|name| db.column(table, name)).collect();
    let sql = format!("SELECT {} FROM {table} {rest}", columns.join(", "));
    let mut query = db.prepare(&CString::new(sql).ok()?)?;
    let row = |row: &Statement<'_>| {
        each(row);
        true
    };
    let complete = match key {
        Some(key) => query.scan(key, row),
        None => query.rows(row),
    };
    complete.then_some(())
}

impl Threads {
    pub(super) fn read(path: &Path, stop: impl Fn() -> bool) -> Option<Self> {
        read_store(path, TABLES, stop, |db| {
            if db
                .prepare(c"SELECT thread_id FROM orchestration_v2_projection_threads")
                .is_some()
            {
                Self::current(db)
            } else {
                Self::older(db)
            }
        })
    }

    fn current(db: &Database) -> Option<Self> {
        let mut threads = BTreeMap::new();
        // The thread that was used last names a session that several of them went on in.
        let mut latest = Vec::new();
        select(
            db,
            "orchestration_v2_projection_threads",
            &["thread_id", "title", "deleted_at", "payload_json"],
            &format!(
                "ORDER BY {} DESC, thread_id",
                db.column("orchestration_v2_projection_threads", "updated_at")
            ),
            None,
            |row| {
                let Some(id) = text(row, 0) else { return };
                let payload = json(row, 3);
                let (lineage, fork) = (&payload["lineage"], &payload["forkedFrom"]);
                // A thread that the user split off is not a subagent.
                let subagent =
                    lineage["relationshipToParent"] == "subagent" && fork["type"] == "node";
                let node = fork["nodeId"].as_str().filter(|_| subagent);
                let parent = lineage["parentThreadId"].as_str();
                let thread = Thread {
                    title: title(row, 1),
                    deleted: row.text(2).is_some(),
                    started_by: node
                        .zip(parent.filter(|parent| *parent != id))
                        .map(|(node, parent)| (node.to_owned(), parent.to_owned())),
                };
                latest.push(id.clone());
                threads.insert(id, thread);
            },
        )?;
        let mut providers = BTreeMap::new();
        select(
            db,
            "orchestration_v2_projection_provider_threads",
            &[
                "provider_thread_id",
                "thread_id",
                "driver",
                "provider",
                "payload_json",
            ],
            "",
            None,
            |row| {
                let payload = json(row, 4);
                let reference = &payload["nativeThreadRef"];
                let driver = text(row, 2);
                let strong = reference["strength"] == "strong"
                    && driver.as_deref() == reference["driver"].as_str();
                let tool = driver.or(text(row, 3)).and_then(|driver| tool(&driver));
                let id = reference["nativeId"].as_str().map(str::trim);
                let id = id.filter(|id| !id.is_empty() && id.len() <= 512);
                let (Some(key), Some(thread), Some(tool), Some(id)) =
                    (text(row, 0), text(row, 1), tool, id)
                else {
                    return;
                };
                let usage = &payload["contextUsage"];
                let tokens = usage["usedTokens"]
                    .as_u64()
                    .zip(usage["maxTokens"].as_u64());
                let provider = Provider {
                    thread,
                    native: native(&(tool, id.to_owned())),
                    strong,
                    context: tokens.and_then(|(used, window)| Context::new(used, window)),
                };
                providers.insert(key, provider);
            },
        )?;
        let mut by_thread = BTreeMap::<&str, Vec<&Provider>>::new();
        for provider in providers.values() {
            by_thread
                .entry(&provider.thread)
                .or_default()
                .push(provider);
        }
        let mut found = Self::default();
        let mut owners = BTreeMap::<&Native, &str>::new();
        let mut shared = Vec::new();
        for id in &latest {
            let thread = &threads[id];
            let mut parent = None;
            for provider in by_thread.get(id.as_str()).into_iter().flatten() {
                let key = &provider.native;
                let tool = key.0;
                if matches!(tool, Tool::Codex | Tool::Claude)
                    || (tool == Tool::Antigravity && provider.strong)
                {
                    let title = thread.title.clone().filter(|_| !thread.deleted);
                    found.titles.entry(key.clone()).or_insert(title);
                }
                if thread.deleted || !provider.strong {
                    continue;
                }
                if owners.insert(key, id).is_some_and(|other| other != id) {
                    shared.push(key);
                }
                if let Some(context) = provider.context.filter(|_| tool == Tool::Antigravity) {
                    found.contexts.entry(key.clone()).or_insert(context);
                }
                if parent.is_none() {
                    parent = Some(parent_of(db, id, thread, &threads, &providers)?);
                }
                if let Some(Some(parent)) = &parent {
                    found.parents.insert(key.clone(), parent.clone());
                }
            }
        }
        // A session of two threads could belong to either parent.
        for key in shared {
            found.parents.remove(key);
        }
        Some(found)
    }

    fn older(db: &Database) -> Option<Self> {
        let mut titles = BTreeMap::new();
        select(
            db,
            "projection_threads",
            &["thread_id", "title", "deleted_at"],
            "",
            None,
            |row| {
                if let (Some(id), Some(title), None) = (text(row, 0), title(row, 1), row.text(2)) {
                    titles.insert(id, title);
                }
            },
        )?;
        let mut found = Self::default();
        select(
            db,
            "provider_session_runtime",
            &["thread_id", "provider_name", "resume_cursor_json"],
            "",
            None,
            |row| {
                let cursor = json(row, 2);
                let (tool, id) = match row.text(1) {
                    None | Some("codex") => (Tool::Codex, &cursor["threadId"]),
                    Some("claudeAgent") => (Tool::Claude, &cursor["resume"]),
                    _ => return,
                };
                if let Some(id) = id.as_str()
                    && let Some(title) = text(row, 0).and_then(|thread| titles.get(&thread))
                {
                    let key = native(&(tool, id.to_owned()));
                    found.older_titles.entry(key).or_insert(title.clone());
                }
            },
        )?;
        Some(found)
    }
}

/// The session that started this thread as a subagent. It isn't always the one that its parent
/// thread goes on in now, so the turn that started it has to say which one it was.
fn parent_of(
    db: &Database,
    id: &str,
    thread: &Thread,
    threads: &BTreeMap<String, Thread>,
    providers: &BTreeMap<String, Provider>,
) -> Option<Option<Native>> {
    let Some((node, parent)) = &thread.started_by else {
        return Some(None);
    };
    let read = |node: &str| {
        let mut found = None;
        select(
            db,
            "orchestration_v2_projection_nodes",
            &[
                "thread_id",
                "kind",
                "root_node_id",
                "provider_thread_id",
                "payload_json",
            ],
            "WHERE node_id = ?1",
            Some(node),
            |row| {
                let [thread, kind, root] = [0, 1, 2].map(|column| text(row, column));
                found = Some([thread, kind, root, node_provider(row, 3, 4)]);
            },
        )?;
        Some(found)
    };
    let Some([Some(owner), Some(kind), Some(root), child]) = read(node)? else {
        return Some(None);
    };
    let Some([Some(root_owner), Some(root_kind), _, Some(starter)]) = read(&root)? else {
        return Some(None);
    };
    if kind != "subagent" || root_kind != "root_turn" || owner != *parent || root_owner != *parent {
        return Some(None);
    }
    // Until the subagent is done, only this table says that the thread is its own.
    let mut tasks = Vec::new();
    if db
        .prepare(c"SELECT subagent_id FROM orchestration_v2_projection_subagents")
        .is_some()
    {
        select(
            db,
            "orchestration_v2_projection_subagents",
            &["thread_id", "child_thread_id", "origin"],
            "WHERE subagent_id = ?1",
            Some(node),
            |row| tasks.push([0, 1, 2].map(|column| text(row, column))),
        )?;
    }
    let ours = |task: &[Option<String>; 3]| {
        task[0].as_ref() == Some(parent) && task[1].as_deref() == Some(id)
    };
    let finished = child.as_ref().and_then(|child| providers.get(child));
    let proven = match child {
        Some(_) => finished.is_some_and(|child| child.thread == id),
        None => tasks
            .iter()
            .any(|task| task[2].as_deref() == Some("app_owned")),
    };
    let starter = providers.get(&starter);
    let starter = starter.filter(|starter| starter.strong && starter.thread == *parent);
    let kept = threads.get(parent).is_some_and(|parent| !parent.deleted);
    let sure = proven && kept && tasks.iter().all(ours);
    Some(
        starter
            .filter(|_| sure)
            .map(|starter| starter.native.clone()),
    )
}

/// Adds what the databases say to these sessions, the first database first.
pub(super) fn add(stores: &[&Threads], config: &Config, sources: &mut Sources) {
    // The newest log of a Codex session comes last.
    let ids: BTreeMap<_, _> = sources
        .keys()
        .map(|key| (native(key), key.1.clone()))
        .collect();
    for (key, source) in sources.iter_mut().filter(|(key, _)| config.tracks(key.0)) {
        let native = native(key);
        let title = stores.iter().find_map(|store| store.titles.get(&native));
        let title = title.cloned().unwrap_or_else(|| {
            let mut older = stores.iter().map(|store| store.older_titles.get(&native));
            older.find_map(|title| title.cloned())
        });
        // Codex names a session itself, or only repeats its first prompt.
        let named = key.0 == Tool::Codex && source.title.is_some() && !source.prompted;
        if title.is_some() && !named {
            source.title = title;
        }
        let context = stores.iter().find_map(|store| store.contexts.get(&native));
        source.context = source.context.or(context.copied());
        let parent = stores.iter().find_map(|store| store.parents.get(&native));
        // Subagents are only shown below a session of the same tool.
        if source.parent.is_none()
            && let Some(parent) = parent.and_then(|parent| ids.get(parent))
            && *parent != key.1
            && native.0 == key.0
        {
            source.parent = Some(parent.clone());
        }
    }
}

/// When a session that T3 Code runs was seen in this state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Seen {
    pub(crate) state: State,
    pub(crate) at_ms: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Runtime {
    version: u32,
    pid: u32,
    started_at: String,
}

/// When the server that writes to this database started, while it runs. A crash leaves its note
/// behind.
fn server_start(database: &Path, now: DateTime<Utc>) -> Option<String> {
    let runtime: Runtime = read_json(&database.with_file_name("server-runtime.json"))?;
    let started = DateTime::parse_from_rfc3339(&runtime.started_at).ok()?;
    let known =
        runtime.version == 1 && (1..=i32::MAX as u32).contains(&runtime.pid) && started <= now;
    let process = known.then(|| process_start(runtime.pid))??;
    // Another program can have got the number since. Linux doesn't count from 1970.
    let own =
        cfg!(target_os = "linux") || process <= started.timestamp_millis().saturating_add(1000);
    own.then_some(runtime.started_at)
}

/// What T3 Code's running server knows about its latest sessions, or `None` while none runs.
pub(crate) fn activity(
    config: &Config,
    running: &RunningDistributions,
    now: DateTime<Utc>,
    stop: impl Fn() -> bool,
) -> Option<BTreeMap<Native, Seen>> {
    let mut activity = None;
    for path in t3_databases(&config.scanner_home) {
        if !path.ends_with("statev2.sqlite") || !running.reaches(&path) || !path.is_file() {
            continue;
        }
        let Some(started) = server_start(&path, now) else {
            continue;
        };
        let found = activity.get_or_insert_with(BTreeMap::new);
        let seen = read_store(&path, TABLES, &stop, |db| read_activity(db, &started, now));
        for (key, seen) in seen.into_iter().flatten() {
            if config.tracks(key.0) {
                found.entry(key).or_insert(seen);
            }
        }
    }
    activity
}

fn time(row: &Statement<'_>, column: i32) -> Option<i64> {
    let time = DateTime::parse_from_rfc3339(row.text(column)?).ok()?;
    Some(time.timestamp_millis())
}

/// Whether a question is still open, or when it was answered last.
#[derive(Default)]
struct Questions {
    waiting: bool,
    /// The turn can end while it waits for a message.
    waiting_after: bool,
    answered_ms: Option<i64>,
}

fn read_activity(db: &Database, started: &str, now: DateTime<Utc>) -> Option<Vec<(Native, Seen)>> {
    let payload = match db.column("orchestration_v2_projection_nodes", "payload_json") {
        "NULL" => "NULL",
        _ => "n.payload_json",
    };
    let requests = format!(
        "SELECT n.provider_thread_id, n.run_id, q.thread_id, q.kind, q.payload_json, q.status, q.resolved_at, n.status, n.completed_at, {payload} FROM orchestration_v2_projection_runtime_requests q JOIN orchestration_v2_projection_nodes n ON n.node_id = q.node_id WHERE q.created_at >= ?1 AND (q.status = 'pending' OR q.kind = 'user_input')"
    );
    let now_ms = now.timestamp_millis();
    let mut questions = BTreeMap::<[Option<String>; 3], Questions>::new();
    let complete = db
        .prepare(&CString::new(requests).ok()?)?
        .scan(started, |row| {
            let capability = json(row, 4);
            let message = match capability["responseCapability"]["type"].as_str() {
                Some("live") => false,
                Some("message") => true,
                _ => return true,
            };
            let kind = row.text(3).unwrap_or_default();
            let input = kind == "user_input";
            let asks = input
                || matches!(
                    kind,
                    "command" | "file-read" | "file-change" | "permission" | "mcp-elicitation"
                );
            let open = row.text(5) == Some("pending")
                && row.text(6).is_none()
                && row.text(7) == Some("waiting")
                && row.text(8).is_none();
            let key = [node_provider(row, 0, 9), text(row, 1), text(row, 2)];
            let questions = questions.entry(key).or_default();
            questions.waiting |= asks && open;
            questions.waiting_after |= input && message && open;
            let over = matches!(row.text(5), Some("resolved" | "cancelled" | "expired"));
            if input && message && over {
                questions.answered_ms = questions.answered_ms.max(time(row, 6));
            }
            true
        });
    if !complete {
        return None;
    }
    let completed = db.column("orchestration_v2_projection_runs", "completed_at");
    let completed = if completed == "NULL" {
        completed
    } else {
        "r.completed_at"
    };
    let sessions = format!(
        "SELECT p.provider_thread_id, r.run_id, p.thread_id, COALESCE(p.driver, p.provider), p.payload_json, p.status, r.status, r.requested_at, {completed}, t.deleted_at FROM orchestration_v2_projection_provider_threads p JOIN orchestration_v2_projection_threads t ON t.thread_id = p.thread_id JOIN orchestration_v2_projection_runs r ON r.provider_thread_id = p.provider_thread_id AND r.ordinal = p.last_run_ordinal WHERE r.requested_at >= ?1 ORDER BY p.updated_at DESC LIMIT {SESSION_LIMIT}"
    );
    let mut found = Vec::new();
    let mut query = db.prepare(&CString::new(sessions).ok()?)?;
    let complete = query.scan(started, |row| {
        let payload = json(row, 4);
        let id = payload["nativeThreadRef"]["nativeId"].as_str();
        let tool = match row.text(3) {
            Some("codex") => Tool::Codex,
            Some("claudeAgent") => Tool::Claude,
            Some("antigravity") => Tool::Antigravity,
            _ => return true,
        };
        let (Some(id), Some(requested)) = (id.filter(|id| !id.is_empty()), time(row, 7)) else {
            return true;
        };
        if requested > now_ms {
            return true;
        }
        let key = [0, 1, 2].map(|column| text(row, column));
        let questions = questions.remove(&key).unwrap_or_default();
        let deleted = time(row, 9);
        let run = row.text(6).unwrap_or_default();
        let (state, at) = match run {
            _ if row.text(9).is_some() => (State::Idle, deleted),
            "running" if questions.waiting => (State::Waiting, Some(now_ms)),
            "completed" if questions.waiting_after => (State::Waiting, Some(now_ms)),
            // An answer after the end counts as well.
            "completed" => (State::Idle, time(row, 8).max(questions.answered_ms)),
            "cancelled" | "interrupted" | "failed" | "rolled_back" => (State::Idle, time(row, 8)),
            "running" if row.text(5) == Some("active") => (State::Running, Some(now_ms)),
            _ => return true,
        };
        if let Some(at_ms) = at.filter(|at| (requested..=now_ms).contains(at)) {
            found.push((native(&(tool, id.to_owned())), Seen { state, at_ms }));
        }
        true
    });
    complete.then_some(found)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::transcripts::TitleCache;
    use crate::transcripts::sqlite::write_fixture;
    use chrono::{SecondsFormat, TimeDelta};
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;

    const MAIN: &str = "11111111-2222-4333-8444-555555555555";
    const CHILD: &str = "21111111-2222-4333-8444-555555555555";

    fn store(config: &Config, name: &str) -> PathBuf {
        let folder = config.scanner_home.join(".t3/userdata");
        fs::create_dir_all(&folder).unwrap();
        folder.join(name)
    }

    fn write(path: &Path, statements: &[String]) {
        let statements: Vec<_> = statements.iter().map(String::as_str).collect();
        write_fixture(path, &statements);
    }

    fn insert(table: &str, values: &[&str]) -> String {
        let values: Vec<_> = values
            .iter()
            .map(|value| match *value {
                "" => "NULL".to_owned(),
                value => format!("'{value}'"),
            })
            .collect();
        format!("INSERT INTO {table} VALUES ({})", values.join(", "))
    }

    fn tables() -> Vec<String> {
        let table = |name: &str, columns: &str| {
            format!("CREATE TABLE orchestration_v2_projection_{name} ({columns})")
        };
        vec![
            table(
                "threads",
                "thread_id, title, deleted_at, updated_at, payload_json",
            ),
            table(
                "provider_threads",
                "provider_thread_id, thread_id, driver, provider, status, last_run_ordinal INTEGER, updated_at, payload_json",
            ),
            table(
                "nodes",
                "node_id, thread_id, kind, root_node_id, provider_thread_id, run_id, status, completed_at",
            ),
            table(
                "subagents",
                "subagent_id, thread_id, child_thread_id, origin",
            ),
            table(
                "runs",
                "run_id, provider_thread_id, ordinal INTEGER, status, requested_at, completed_at",
            ),
            table(
                "runtime_requests",
                "node_id, thread_id, kind, status, created_at, resolved_at, payload_json",
            ),
            "CREATE TABLE auth_sessions (token)".into(),
        ]
    }

    fn thread(id: &str, title: &str, deleted: &str, parent: Option<(&str, &str)>) -> String {
        let payload = parent.map_or(json!({}), |(node, thread)| {
            json!({
                "lineage": {"relationshipToParent": "subagent", "parentThreadId": thread},
                "forkedFrom": {"type": "node", "nodeId": node},
            })
        });
        let table = "orchestration_v2_projection_threads";
        insert(table, &[id, title, deleted, id, &payload.to_string()])
    }

    fn provider(id: &str, thread: &str, driver: &str, native: &str) -> String {
        let payload = json!({
            "nativeThreadRef": {"driver": driver, "nativeId": native, "strength": "strong"},
            "contextUsage": {"usedTokens": 250, "maxTokens": 1000},
        });
        let table = "orchestration_v2_projection_provider_threads";
        let payload = payload.to_string();
        insert(
            table,
            &[id, thread, driver, "", "active", "1", id, &payload],
        )
    }

    fn node(id: &str, thread: &str, kind: &str, root: &str, provider: &str) -> String {
        let table = "orchestration_v2_projection_nodes";
        insert(table, &[id, thread, kind, root, provider, "", "", ""])
    }

    fn task(node: &str, thread: &str, child: &str) -> String {
        let table = "orchestration_v2_projection_subagents";
        insert(table, &[node, thread, child, "app_owned"])
    }

    /// What newer versions write: only the payload of a node names its provider.
    fn in_payload() -> [String; 2] {
        let table = "orchestration_v2_projection_nodes";
        [
            format!("ALTER TABLE {table} ADD COLUMN payload_json"),
            format!(
                r#"UPDATE {table} SET payload_json = '{{"providerThreadId":"' || provider_thread_id || '"}}', provider_thread_id = NULL"#
            ),
        ]
    }

    fn scan(config: &Config, keys: &[(Tool, &str)]) -> Sources {
        let keys = keys.iter().map(|&(tool, id)| (tool, id.to_owned()));
        TitleCache::default()
            .scan_home(config, keys, &Default::default(), || false)
            .sources
    }

    #[test]
    fn threads_name_the_sessions_of_the_tools_they_run() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let mut rows = tables();
        rows.extend([
            thread("a", "Sort the shelves", "", None),
            provider("pa", "a", "codex", &MAIN.to_uppercase()),
            thread("b", "New thread", "", None),
            provider("pb", "b", "claudeAgent", "unnamed"),
            thread("c", "Gone", "2026-01-01T00:00:00Z", None),
            provider("pc", "c", "claudeAgent", "deleted"),
            thread("d", "Talk to the sky", "", None),
            provider("pd", "d", "antigravity", "sky"),
            // The names of other tools are their own.
            thread("e", "Someone else", "", None),
            provider("pe", "e", "opencode", "open"),
        ]);
        write(&store(&config, "statev2.sqlite"), &rows);
        let older = |thread: &str, title: &str, driver: &str, cursor: serde_json::Value| {
            [
                insert("projection_threads", &[thread, title, ""]),
                insert(
                    "provider_session_runtime",
                    &[thread, driver, &cursor.to_string()],
                ),
            ]
        };
        let mut rows = vec![
            "CREATE TABLE projection_threads (thread_id, title, deleted_at)".to_owned(),
            "CREATE TABLE provider_session_runtime (thread_id, provider_name, resume_cursor_json)"
                .to_owned(),
        ];
        for row in [
            older("1", "Stale", "codex", json!({"threadId": MAIN})),
            older(
                "2",
                "Stale too",
                "claudeAgent",
                json!({"resume": "unnamed"}),
            ),
            older(
                "3",
                "From before",
                "claudeAgent",
                json!({"resume": "before"}),
            ),
        ] {
            rows.extend(row);
        }
        write(&store(&config, "state.sqlite"), &rows);
        let rollout = format!("rollout-2026-08-01T10-00-00-{MAIN}");
        let keys = [
            (Tool::Codex, rollout.as_str()),
            (Tool::Claude, "before"),
            (Tool::Claude, "deleted"),
            (Tool::Claude, "unnamed"),
            (Tool::OpenCode, "open"),
            (Tool::Antigravity, "sky"),
        ];
        let found = scan(&config, &keys);
        let named = |tool, id: &str| found[&(tool, id.to_owned())].title.as_deref();
        assert_eq!(named(Tool::Codex, &rollout), Some("Sort the shelves"));
        assert_eq!(named(Tool::Claude, "before"), Some("From before"));
        assert_eq!(named(Tool::Claude, "deleted"), None);
        assert_eq!(named(Tool::Claude, "unnamed"), None);
        assert_eq!(named(Tool::OpenCode, "open"), None);
        assert_eq!(named(Tool::Antigravity, "sky"), Some("Talk to the sky"));
        let context = |tool, id: &str| found[&(tool, id.to_owned())].context;
        assert_eq!(context(Tool::Antigravity, "sky"), Context::new(250, 1000));
        // The logs of the others say it, and are never older.
        assert_eq!(context(Tool::Codex, &rollout), None);
    }

    #[test]
    fn a_name_from_codex_stays_but_not_the_first_prompt() {
        let threads = Threads {
            titles: [("own", "T3"), ("prompt", "Better")]
                .map(|(id, title)| ((Tool::Codex, id.to_owned()), Some(title.to_owned())))
                .into(),
            ..Threads::default()
        };
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let source = |id: &str, prompted| {
            let source = super::super::SessionSource {
                title: Some("Codex".into()),
                prompted,
                ..Default::default()
            };
            ((Tool::Codex, id.to_owned()), source)
        };
        let mut sources = Sources::from([source("own", false), source("prompt", true)]);
        add(&[&threads], &config, &mut sources);
        let titles: Vec<_> = sources
            .values()
            .map(|source| source.title.as_deref())
            .collect();
        assert_eq!(titles, [Some("Codex"), Some("Better")]);
    }

    #[test]
    fn only_a_proven_subagent_goes_below_the_session_that_started_it() {
        let parent = |rows: &[String]| {
            let root = tempfile::tempdir().unwrap();
            let config = Config::fixture(root.path());
            let mut all = tables();
            all.extend([
                thread("main", "Main", "", None),
                provider("p-main", "main", "codex", MAIN),
                provider("p-child", "child", "codex", CHILD),
                node("root", "main", "root_turn", "root", "p-main"),
            ]);
            all.extend_from_slice(rows);
            write(&store(&config, "statev2.sqlite"), &all);
            let main = format!("rollout-2026-08-01T10-00-00-{MAIN}");
            let found = scan(&config, &[(Tool::Codex, &main), (Tool::Codex, CHILD)]);
            assert_eq!(found[&(Tool::Codex, main.clone())].parent, None);
            let parent = found[&(Tool::Codex, CHILD.to_owned())].parent.clone();
            assert!(parent.as_ref().is_none_or(|parent| *parent == main));
            parent.is_some()
        };
        let child = || thread("child", "Child", "", Some(("sub", "main")));
        let works = || node("sub", "main", "subagent", "root", "");
        let done = || node("sub", "main", "subagent", "root", "p-child");
        assert!(parent(&[child(), works(), task("sub", "main", "child")]));
        assert!(parent(&[child(), done()]));
        assert!(parent(&[&[child(), done()], &in_payload()[..]].concat()));
        // Nothing says that the thread belongs to the task.
        assert!(!parent(&[child(), works()]));
        assert!(!parent(&[child(), done(), task("sub", "main", "other")]));
        // The user split it off, or deleted it.
        assert!(!parent(&[thread("child", "Child", "", None), done()]));
        let deleted = thread(
            "child",
            "Child",
            "2026-01-01T00:00:00Z",
            Some(("sub", "main")),
        );
        assert!(!parent(&[deleted, done()]));
        // A second thread with the same session could have another parent.
        let twin = [
            thread("twin", "Twin", "", None),
            provider("p-twin", "twin", "codex", CHILD),
        ];
        assert!(!parent(&[&[child(), done()], &twin[..]].concat()));
    }

    /// A T3 Code server that started just now, in the process of the test.
    pub(crate) struct Server {
        pub(crate) started: DateTime<Utc>,
        rows: Vec<String>,
    }

    impl Server {
        pub(crate) fn new() -> Self {
            Self {
                started: Utc::now(),
                rows: tables(),
            }
        }

        fn after(&self, seconds: i64) -> String {
            let time = self.started + TimeDelta::seconds(seconds);
            time.to_rfc3339_opts(SecondsFormat::Millis, true)
        }

        /// A session whose last turn began after a second, and ended after `ended` seconds.
        pub(crate) fn session(&mut self, driver: &str, id: &str, status: &str, ended: Option<i64>) {
            let (thread_id, provider_id) = (format!("t-{id}"), format!("p-{id}"));
            let ended = ended.map(|ended| self.after(ended)).unwrap_or_default();
            let table = "orchestration_v2_projection_runs";
            let run = format!("r-{id}");
            let run = [&run, &provider_id, "1", status, &self.after(1), &ended];
            let run = insert(table, &run);
            self.rows.extend([
                thread(&thread_id, "", "", None),
                provider(&provider_id, &thread_id, driver, id),
                run,
            ]);
        }

        pub(crate) fn names(&mut self, id: &str, title: &str) {
            self.rows.push(format!(
                "UPDATE orchestration_v2_projection_threads SET title = '{title}' WHERE thread_id = 't-{id}'"
            ));
        }

        /// A question in the last turn, open or answered after `answered` seconds.
        pub(crate) fn asks(&mut self, id: &str, kind: &str, answer: &str, answered: Option<i64>) {
            let [node, thread, provider, run] =
                ["n", "t", "p", "r"].map(|part| format!("{part}-{id}"));
            let status = if answered.is_some() {
                "resolved"
            } else {
                "pending"
            };
            let answered = answered.map(|after| self.after(after)).unwrap_or_default();
            let payload = json!({"responseCapability": {"type": answer}}).to_string();
            let nodes = "orchestration_v2_projection_nodes";
            let requests = "orchestration_v2_projection_runtime_requests";
            self.rows.extend([
                insert(
                    nodes,
                    &[&node, &thread, "tool", "", &provider, &run, "waiting", ""],
                ),
                insert(
                    requests,
                    &[
                        &node,
                        &thread,
                        kind,
                        status,
                        &self.after(2),
                        &answered,
                        &payload,
                    ],
                ),
            ]);
        }

        pub(crate) fn write(&self, config: &Config) -> PathBuf {
            let path = store(config, "statev2.sqlite");
            write(&path, &self.rows);
            let note = path.with_file_name("server-runtime.json");
            let runtime = json!({
                "version": 1, "pid": std::process::id(), "startedAt": self.after(0),
            });
            fs::write(&note, runtime.to_string()).unwrap();
            note
        }
    }

    #[test]
    fn a_running_server_says_which_sessions_wait() {
        use State::{Idle, Running, Waiting};
        let root = tempfile::tempdir().unwrap();
        let mut config = Config::fixture(root.path());
        let mut server = Server::new();
        server.session("codex", "works", "running", None);
        server.session("codex", "approval", "running", None);
        server.asks("approval", "command", "live", None);
        server.session("codex", "allowed", "running", None);
        server.asks("allowed", "command", "live", Some(3));
        server.session("claudeAgent", "question", "completed", Some(3));
        server.asks("question", "user_input", "message", None);
        server.session("claudeAgent", "answered", "completed", Some(3));
        server.asks("answered", "user_input", "message", Some(5));
        // Only a message can still be answered once the turn is over.
        server.session("claudeAgent", "late", "completed", Some(3));
        server.asks("late", "command", "live", None);
        server.session("antigravity", "stopped", "interrupted", Some(4));
        server.session("codex", "queued", "queued", None);
        server.session("cursor", "other", "running", None);
        let note = server.write(&config);
        let now = server.started + TimeDelta::seconds(10);
        let look = |config: &Config, now| activity(config, &Default::default(), now, || false);
        let at = |seconds: i64| (server.started + TimeDelta::seconds(seconds)).timestamp_millis();
        let seen = |config: &Config| -> Vec<_> {
            let seen = look(config, now).unwrap().into_iter();
            seen.map(|((_, id), seen)| (id, seen.state, seen.at_ms))
                .collect()
        };
        let expected = [
            ("allowed", Running, 10),
            ("approval", Waiting, 10),
            ("works", Running, 10),
            ("answered", Idle, 5),
            ("late", Idle, 3),
            ("question", Waiting, 10),
            ("stopped", Idle, 4),
        ];
        let expected = expected.map(|(id, state, after)| (id.to_owned(), state, at(after)));
        assert_eq!(seen(&config), expected);
        let newer = tempfile::tempdir().unwrap();
        let other = Config::fixture(newer.path());
        server.rows.extend(in_payload());
        server.write(&other);
        assert_eq!(seen(&other), expected);

        config.untracked.insert(Tool::Codex);
        assert_eq!(look(&config, now).unwrap().len(), 4);
        // A note from before this process began is from a server that is gone.
        let stale = json!({
            "version": 1, "pid": std::process::id(), "startedAt": "2020-01-01T00:00:00.000Z",
        });
        fs::write(&note, stale.to_string()).unwrap();
        if cfg!(not(target_os = "linux")) {
            assert_eq!(look(&config, now), None);
        }
        fs::remove_file(note).unwrap();
        assert_eq!(look(&config, now), None);
    }
}
