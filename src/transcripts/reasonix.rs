use super::{
    Backing, Room, Sources, Transcript, Turn, TurnParser, Turns, add_tool, after_blocks,
    clean_title, finish_turns, for_reader, model_name, open_local, ordinary, preview, timestamp,
};
use crate::usage::wsl::path_is_available;
use crate::usage::{Config, Session, SessionCost, Tokens, Tool, reasonix_state};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

fn ordinary_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir() && ordinary(&meta))
}

fn read_json(path: &Path, root: &Path) -> Option<Value> {
    if path
        .canonicalize()
        .ok()
        .is_none_or(|actual| actual != path || !actual.starts_with(root))
    {
        return None;
    }
    let mut data = Vec::new();
    open_local(path)
        .ok()?
        .take(512 * 1024 + 1)
        .read_to_end(&mut data)
        .ok()?;
    (data.len() <= 512 * 1024)
        .then(|| serde_json::from_slice(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data)).ok())
        .flatten()
}

fn first<'a>(sources: &[&'a Value], keys: &[&str]) -> Option<&'a Value> {
    sources.iter().find_map(|source| {
        keys.iter()
            .find_map(|&key| source.get(key).filter(|value| !value.is_null()))
    })
}

fn string<'a>(sources: &[&'a Value], keys: &[&str]) -> Option<&'a str> {
    first(sources, keys)?
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn number(sources: &[&Value], keys: &[&str]) -> Option<u64> {
    let value = first(sources, keys)?;
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

fn date(sources: &[&Value]) -> Option<DateTime<Utc>> {
    timestamp(first(
        sources,
        &[
            "ts",
            "timestamp",
            "created_at",
            "createdAt",
            "updated_at",
            "updatedAt",
        ],
    )?)
}

fn quantities(sources: &[&Value]) -> Option<Tokens> {
    let cache_read = number(
        sources,
        &[
            "cacheHitTokens",
            "cache_hit_tokens",
            "cacheReadTokens",
            "cache_read_tokens",
            "promptCacheHitTokens",
            "prompt_cache_hit_tokens",
            "cachedInputTokens",
            "cached_input_tokens",
        ],
    );
    let input = number(
        sources,
        &[
            "cacheMissTokens",
            "cache_miss_tokens",
            "promptCacheMissTokens",
            "prompt_cache_miss_tokens",
            "cacheMiss",
            "cache_miss",
        ],
    )
    .or_else(|| {
        number(
            sources,
            &[
                "promptTokens",
                "prompt_tokens",
                "inputTokens",
                "input_tokens",
            ],
        )
        .map(|prompt| prompt.saturating_sub(cache_read.unwrap_or(0)))
    });
    let output = number(
        sources,
        &[
            "completionTokens",
            "completion_tokens",
            "outputTokens",
            "output_tokens",
        ],
    );
    let cache_write = number(
        sources,
        &[
            "cacheWriteTokens",
            "cache_write_tokens",
            "promptCacheWriteTokens",
            "prompt_cache_write_tokens",
        ],
    );
    if [input, output, cache_read, cache_write]
        .into_iter()
        .all(|value| value.is_none())
    {
        return None;
    }
    Some(Tokens {
        input: input.unwrap_or(0),
        output: output.unwrap_or(0),
        cache_read: cache_read.unwrap_or(0),
        cache_write: cache_write.unwrap_or(0),
        reasoning: number(
            sources,
            &[
                "reasoningTokens",
                "reasoning_tokens",
                "reasoningOutputTokens",
                "reasoning_output_tokens",
            ],
        )
        .unwrap_or(0),
    })
}

fn directories(root: &Path) -> Vec<PathBuf> {
    let projects = root.join("projects");
    let mut routed: Vec<_> = fs::read_dir(projects)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry
                .metadata()
                .is_ok_and(|meta| meta.is_dir() && ordinary(&meta))
        })
        .map(|entry| entry.path().join("sessions"))
        .collect();
    routed.sort();
    std::iter::once(root.join("sessions"))
        .chain(routed)
        .filter(|path| ordinary_directory(path))
        .collect()
}

/// The scanner doesn't list these sessions, so its tool filter doesn't cover them.
fn state_root(config: &Config) -> Option<PathBuf> {
    config
        .tracks(Tool::Reasonix)
        .then(|| reasonix_state(&config.scanner_home))
}

pub(crate) fn append_sessions(
    config: &Config,
    sessions: &mut Vec<Session>,
    sources: &mut Sources,
    cancelled: &impl Fn() -> bool,
) {
    let Some(root) = state_root(config)
        .filter(|root| path_is_available(root) && ordinary_directory(root))
        .and_then(|root| root.canonicalize().ok())
    else {
        return;
    };
    let mut latest = BTreeMap::<String, (Session, super::SessionSource)>::new();
    for directory in directories(&root) {
        let mut preferred = BTreeMap::new();
        for entry in fs::read_dir(&directory).into_iter().flatten().flatten() {
            if cancelled() {
                return;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if let Some(stem) = name.strip_suffix(".jsonl.meta") {
                preferred.insert(stem.to_owned(), entry.path());
            } else if let Some(stem) = name.strip_suffix(".meta.json") {
                preferred
                    .entry(stem.to_owned())
                    .or_insert_with(|| entry.path());
            }
        }
        for (stem, path) in preferred {
            if cancelled() {
                return;
            }
            let Some(meta) = read_json(&path, &root) else {
                continue;
            };
            let layers = [
                &meta,
                &meta["BranchMeta"],
                &meta["branchMeta"],
                &meta["branch_meta"],
                &meta["branch"],
            ];
            let Some(raw_id) = string(&layers, &["id", "ID"]).filter(|id| id.len() <= 256) else {
                continue;
            };
            let id = format!("reasonix:{raw_id}");
            let events = directory.join(format!("{stem}.events.jsonl"));
            let transcript = fs::symlink_metadata(&events)
                .ok()
                .filter(|meta| meta.is_file() && ordinary(meta))
                .map(|meta| Transcript {
                    tool: Tool::Reasonix,
                    path: events,
                    root: root.clone(),
                    modified: meta.modified().ok(),
                    len: meta.len(),
                    backing: Backing::Reasonix,
                });
            let telemetry = read_json(
                &directory.join(format!("{stem}.jsonl.telemetry.json")),
                &root,
            )
            .unwrap_or_default();
            let usage = &telemetry["usage"];
            let total = number(&[usage], &["totalTokens", "total_tokens"]);
            if total.is_none() && transcript.is_none() {
                continue;
            }
            let mut tokens = quantities(&[usage]).unwrap_or_default();
            // Native session telemetry keeps reasoning within completion.
            tokens.reasoning = 0;
            let cost = first(&[usage], &["sessionCostUsd", "session_cost_usd"])
                .and_then(Value::as_f64)
                .filter(|cost| cost.is_finite() && *cost >= 0.0);
            let project = string(&layers, &["workspace_root", "workspaceRoot", "cwd"])
                .and_then(|root| root.rsplit(['/', '\\']).find(|part| !part.is_empty()))
                .and_then(clean_title);
            let model = first(&layers, &["model"]).and_then(model_name);
            let title = string(
                &layers,
                &[
                    "custom_title",
                    "customTitle",
                    "name",
                    "topic_title",
                    "topicTitle",
                    "preview",
                ],
            )
            .and_then(clean_title);
            let last_active_ms = first(
                &layers,
                &["updated_at", "updatedAt", "created_at", "createdAt"],
            )
            .and_then(timestamp)
            .map(|time| time.timestamp_millis());
            let session = Session {
                tool: Tool::Reasonix,
                id: id.clone(),
                last_active_ms,
                tokens,
                models: model.into_iter().map(|model| (model, tokens)).collect(),
                projects: project.into_iter().collect(),
                local_cost: SessionCost {
                    usd: cost.unwrap_or(0.0),
                    unpriced: if cost.is_some() {
                        0
                    } else {
                        total.unwrap_or(0)
                    },
                },
                native_total: total,
                recorded_calls: None,
                metadata: Default::default(),
            };
            if latest
                .get(&id)
                .is_none_or(|(existing, _)| last_active_ms > existing.last_active_ms)
            {
                latest.insert(
                    id,
                    (
                        session,
                        super::SessionSource {
                            title,
                            transcript,
                            ..Default::default()
                        },
                    ),
                );
            }
        }
    }
    for (id, (session, source)) in latest {
        sources.insert((Tool::Reasonix, id), source);
        sessions.push(session);
    }
}

/// What Reasonix itself puts before a prompt.
const CONTEXT: [&str; 9] = [
    "response-language",
    "reasoning-language",
    "memory-update",
    "background-jobs",
    "active-goal",
    "autoresearch-runtime",
    "hook-context",
    "capability-route",
    "interrupted-turn-recovery",
];

/// What was typed, without the blocks that Reasonix wraps around it.
fn typed(text: &str) -> String {
    const PLAN: [&str; 2] = [
        "<memory-compiler-execution>",
        "</memory-compiler-execution>",
    ];
    let mut kept = String::new();
    let mut rest = text;
    while let Some((before, plan)) = rest.split_once(PLAN[0]) {
        kept.push_str(before);
        let Some((plan, after)) = plan.split_once(PLAN[1]) else {
            rest = "";
            break;
        };
        let plan: Value = serde_json::from_str(plan).unwrap_or_default();
        let event = string(&[&plan["planner_ir"], &plan], &["source_event"]);
        // One inside the event itself isn't opened again.
        kept.push_str(&event.unwrap_or_default().replace(PLAN[0], ""));
        rest = after;
    }
    kept.push_str(rest);
    let mut text = after_blocks(&kept, &CONTEXT).trim();
    while let Some(start) = ["delivery-runtime", "memory-recall"]
        .iter()
        .find_map(|tag| {
            let closed = text.ends_with(&format!("</{tag}>"));
            closed.then(|| text.rfind(&format!("<{tag}>"))).flatten()
        })
    {
        text = text[..start].trim_end();
    }
    text.to_owned()
}

fn prompt(sources: &[&Value], keys: &[&str]) -> Option<String> {
    let fields = sources
        .iter()
        .flat_map(|source| keys.iter().map(|&key| &source[key]));
    let mut texts = fields.map(|value| match value {
        Value::Array(parts) => {
            let texts = parts.iter().filter_map(|part| {
                part.as_str()
                    .or_else(|| string(&[part], &["text", "content", "value"]))
            });
            typed(&texts.take(32).map(typed).collect::<Vec<_>>().join(" "))
        }
        value => typed(value.as_str().unwrap_or_default()),
    });
    // The first field is what was typed. The others can be all there is.
    let text = texts.find(|text| !text.is_empty())?;
    if [
        "<reasoning-language>",
        "<compaction-summary>",
        "Plan approved —",
        "You are already in the executor phase",
        "The previous assistant response",
        "Summary of earlier conversation",
        "Summary of the earlier conversation",
        "Summary of the later conversation",
        "Continue pursuing the active goal",
        "Host final-answer readiness check failed",
        "The agent signaled goal completion",
    ]
    .iter()
    .any(|prefix| text.starts_with(prefix))
    {
        return None;
    }
    preview([text.as_str()])
}

enum Message {
    Prompt(String),
    Turn(Turn),
    Ignored,
}

fn tools(target: &mut Vec<String>, source: &Value) {
    if let Some(list) = source.as_array() {
        for row in list.iter().take(128) {
            tools(target, row);
        }
    } else {
        let name = source.as_str().or_else(|| {
            string(
                &[source, &source["function"]],
                &["name", "tool_name", "toolName"],
            )
        });
        add_tool(target, name.and_then(clean_title));
    }
}

fn snapshot_message(record: &Value, fallback: Option<DateTime<Utc>>) -> Message {
    match string(&[record], &["role", "kind"]) {
        Some("user") if record["internal"] != true && record["synthetic"] != true => {
            prompt(&[record], &["raw_content", "rawContent", "content", "text"])
                .map_or(Message::Ignored, Message::Prompt)
        }
        Some("assistant" | "model")
            if record["local_only"] != true && record["localOnly"] != true =>
        {
            let mut turn = Turn {
                time: date(&[record]).or(fallback),
                unavailable: true,
                ..Turn::default()
            };
            if let Some(calls) = first(&[record], &["tool_calls", "toolCalls", "tools"]) {
                tools(&mut turn.tools, calls);
            }
            Message::Turn(turn)
        }
        _ => Message::Ignored,
    }
}

#[derive(Default)]
struct Legacy {
    messages: Vec<Message>,
    tools_by_turn: BTreeMap<String, Vec<String>>,
}

impl Legacy {
    fn push(&mut self, kind: &str, root: &Value, payload: &Value) {
        let scope = [payload, root];
        let turn_id = string(&scope, &["turn", "turn_id", "turnId"])
            .map(str::to_owned)
            .or_else(|| number(&scope, &["turn", "turn_id", "turnId"]).map(|n| n.to_string()))
            .unwrap_or_default();
        if matches!(kind, "user.message" | "user_message") {
            if payload["internal"] != true
                && payload["synthetic"] != true
                && let Some(title) = prompt(
                    &scope,
                    &["raw_content", "rawContent", "content", "text", "message"],
                )
            {
                self.messages.push(Message::Prompt(title));
            }
        } else if kind.starts_with("tool.") {
            let list = self.tools_by_turn.entry(turn_id).or_default();
            for source in [payload, &payload["toolCall"], &payload["tool_call"]] {
                tools(list, source);
            }
        } else if matches!(kind, "model.final" | "model_final") {
            let mut names = self.tools_by_turn.remove(&turn_id).unwrap_or_default();
            for name in self.tools_by_turn.remove("").unwrap_or_default() {
                add_tool(&mut names, Some(name));
            }
            if let Some(calls) = first(&scope, &["toolCalls", "tool_calls", "tools"]) {
                tools(&mut names, calls);
            }
            let usage =
                first(&scope, &["usage", "token_usage", "tokenUsage"]).unwrap_or(&Value::Null);
            let measured = quantities(&[usage]);
            let tokens = measured.unwrap_or_default();
            let turn = Turn {
                time: date(&[root, payload]),
                input: tokens.input,
                output: tokens.output,
                cache_read: tokens.cache_read,
                cache_write: tokens.cache_write,
                reasoning: tokens.reasoning,
                tools: names,
                unavailable: measured.is_none(),
                ..Turn::default()
            };
            self.messages.push(Message::Turn(turn));
        }
    }
}

#[derive(PartialEq, Eq)]
enum Format {
    Snapshot,
    Legacy,
}

pub(super) fn read_turns(
    source: &Transcript,
    cancelled: impl Fn() -> bool,
) -> Result<Turns, &'static str> {
    let file = source
        .open()
        .map_err(|_| "Reasonix session transcript is unavailable.")?;
    let room = Room::new();
    let mut format = None;
    let mut snapshot = Vec::new();
    let mut legacy = Legacy::default();
    let mut records = 0;
    let scan = for_reader(
        file,
        0,
        || cancelled() || room.is_full(0),
        |line| {
            records += 1;
            if room.is_full(records / 10) {
                return false;
            }
            let line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
            if line.iter().all(u8::is_ascii_whitespace) {
                return true;
            }
            let Ok(record) = serde_json::from_slice::<Value>(line) else {
                return false;
            };
            let payload = [&record["payload"], &record["data"]]
                .into_iter()
                .find(|value| value.is_object())
                .unwrap_or(&record);
            let fields = ["event_type", "eventType", "kind", "type"];
            let root_kind = string(&[&record], &fields).unwrap_or_default();
            let kind = if root_kind == "event" || root_kind.is_empty() {
                string(&[payload], &fields).unwrap_or_default()
            } else {
                root_kind
            };
            let version = record
                .get("schema_version")
                .or_else(|| record.get("schemaVersion"));
            let incoming = if matches!(root_kind, "replace" | "append")
                && version.and_then(Value::as_u64) == Some(1)
            {
                Format::Snapshot
            } else if version.is_none()
                && payload
                    .get("schema_version")
                    .or_else(|| payload.get("schemaVersion"))
                    .is_none()
                && (matches!(
                    kind,
                    "user.message"
                        | "user_message"
                        | "model.final"
                        | "model_final"
                        | "model.turn.started"
                ) || kind.starts_with("tool."))
            {
                Format::Legacy
            } else {
                return false;
            };
            if format.as_ref().is_some_and(|format| *format != incoming) {
                return false;
            }
            format = Some(incoming);
            if format == Some(Format::Snapshot) {
                let messages = match record.get("messages") {
                    Some(Value::Array(messages)) => messages.as_slice(),
                    None => &[],
                    _ => return false,
                };
                if root_kind == "replace" {
                    snapshot.clear();
                } else if record["message_index"].as_u64() != Some(snapshot.len() as u64) {
                    return false;
                }
                if room.is_full((snapshot.len() + messages.len()).saturating_sub(1)) {
                    return false;
                }
                let time = (root_kind == "append").then(|| date(&[&record])).flatten();
                snapshot.extend(
                    messages
                        .iter()
                        .map(|message| snapshot_message(message, time)),
                );
            } else {
                if room.is_full(legacy.messages.len()) {
                    return false;
                }
                legacy.push(kind, &record, payload);
            }
            true
        },
    )
    .map_err(|_| "Could not read the Reasonix session transcript.")?;
    room.check()?;
    let messages = if format == Some(Format::Snapshot) {
        snapshot
    } else {
        legacy.messages
    };
    let mut parser = TurnParser::default();
    let mut rows = Vec::new();
    for message in messages {
        match message {
            Message::Prompt(text) => parser.next_prompt = Some(text),
            Message::Turn(turn) => parser.push_reply(turn, &mut rows),
            Message::Ignored => (),
        }
    }
    Ok(finish_turns(rows, parser.prompts, scan.complete, true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_prompt_loses_what_reasonix_put_around_it() {
        let plan =
            |body: &str| format!("<memory-compiler-execution>{body}</memory-compiler-execution>");
        for (record, title) in [
            (
                json!({"content":"<active-goal id=\"1\">Ship</active-goal>\n<Hook-Context>x</Hook-Context> Sort shelves\n<delivery-runtime>y</delivery-runtime>\n<memory-recall>z</memory-recall>"}),
                Some("Sort shelves"),
            ),
            (
                json!({"content":["<memory-update>x</memory-update>", {"text":"Sort"}, {"text":"shelves"}]}),
                Some("Sort shelves"),
            ),
            (
                json!({"content":plan("{\"planner_ir\":{\"source_event\":\"Sort shelves\"}}")}),
                Some("Sort shelves"),
            ),
            (
                json!({"content":format!("Sort {} shelves", plan("damaged"))}),
                Some("Sort shelves"),
            ),
            (
                json!({"content":"Sort shelves <memory-compiler-execution>{"}),
                Some("Sort shelves"),
            ),
            // What was typed can be missing from its own field.
            (
                json!({"raw_content":"", "content":"Sort shelves"}),
                Some("Sort shelves"),
            ),
            (
                json!({"rawContent":"Sort shelves", "content":"Other"}),
                Some("Sort shelves"),
            ),
            (
                json!({"content":"What does <active-goal>x</active-goal> do?"}),
                Some("What does <active-goal>x</active-goal> do?"),
            ),
            (json!({"content":"<hook-context>x</hook-context>"}), None),
            (
                json!({"content":"<active-goal>x</active-goal>Continue pursuing the active goal"}),
                None,
            ),
            (
                json!({"content":"Summary of earlier conversation (compacted up to here): x"}),
                None,
            ),
        ] {
            let mut record = record;
            record["role"] = "user".into();
            let found = match snapshot_message(&record, None) {
                Message::Prompt(title) => Some(title),
                _ => None,
            };
            assert_eq!(found.as_deref(), title, "{record}");
        }
    }

    #[test]
    fn untracked_reasonix_sessions_are_left_out() {
        let folder = tempfile::tempdir().unwrap();
        let mut config = Config::fixture(folder.path());
        assert!(state_root(&config).is_some());
        config.untracked.insert(Tool::Reasonix);
        assert!(state_root(&config).is_none());
    }
}
