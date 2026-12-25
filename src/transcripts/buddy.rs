use super::{Turn, clean_title, model_name, open_local, timestamp};
use crate::session_activity::State;
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

/// The session one of the first records names. `session-meta` names the agent instead.
pub(super) fn first_session_id(path: &Path) -> Option<String> {
    BufReader::new(open_local(path).ok()?.take(256 * 1024))
        .split(b'\n')
        .take(16)
        .map_while(Result::ok)
        .find_map(|line| {
            let line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&line);
            let record: Value = serde_json::from_slice(line).ok()?;
            let id = record["sessionId"].as_str().filter(|id| !id.is_empty())?;
            (record["type"] != "session-meta").then(|| id.to_owned())
        })
}

/// Whether the last turn still works. Text written before a tool call is a finished reply too, so
/// the next step opens the turn again.
pub(crate) fn state<'a>(rows: impl Iterator<Item = &'a [u8]>) -> Option<State> {
    let mut state = None;
    let mut closed = false;
    for row in rows {
        let Ok(entry) = serde_json::from_slice::<Value>(row) else {
            continue;
        };
        let kind = entry["type"].as_str();
        state = Some(match (kind, entry["status"].as_str()) {
            // The result of a cancelled tool can follow the end of its turn.
            (Some("function_call_result"), _) if closed => continue,
            (Some("function_call_result" | "function_call" | "reasoning"), _) => State::Running,
            (Some("acp-terminal-state"), _) => State::Idle,
            (Some("message"), Some("completed")) if entry["role"] == "assistant" => State::Idle,
            (Some("message"), Some("incomplete")) if entry["role"] == "assistant" => State::Running,
            _ if prompt(&entry).is_some() => State::Running,
            _ => continue,
        });
        closed = kind == Some("acp-terminal-state");
    }
    state
}

pub(super) fn prompt(entry: &Value) -> Option<String> {
    if entry["type"] != "message"
        || entry["role"] != "user"
        || [
            "skipRun",
            "isMeta",
            "isCompactInternal",
            "isSummary",
            "isCompacted",
            "isSubAgent",
        ]
        .into_iter()
        .any(|name| entry["providerData"][name] == true)
    {
        return None;
    }
    let mut joined;
    let text = if let Some(text) = entry["content"].as_str() {
        text
    } else {
        joined = String::new();
        for part in entry["content"].as_array()? {
            if let Some(text) = part.as_str().or_else(|| {
                (part["type"] == "input_text")
                    .then(|| part["text"].as_str())
                    .flatten()
            }) {
                joined.push_str(text);
            }
        }
        &joined
    };
    let text = text
        .split_once("<user_query>")
        .and_then(|(_, text)| text.split_once("</user_query>").map(|(text, _)| text))
        .unwrap_or(text)
        .trim();
    if let Some(tag) = text.strip_prefix('<') {
        let name = tag
            .trim_start_matches('/')
            .split(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-')))
            .next()?;
        if [
            "command-name",
            "command-message",
            "command-args",
            "local-command-stdout",
            "local-command-caveat",
            "bash-input",
            "bash-stdout",
            "bash-stderr",
            "system-reminder",
            "task-notification",
            "teammate-message",
            "conversation_history_summary",
            "cb_summary",
        ]
        .contains(&name)
        {
            return None;
        }
    }
    clean_title(&text[..text.floor_char_boundary(text.len().min(512))])
}

pub(super) struct Response<'a> {
    pub id: Option<&'a str>,
    pub tool: Option<String>,
    pub turn: Option<Turn>,
    pub time: Option<DateTime<Utc>>,
}

pub(super) fn response(entry: &Value) -> Option<Response<'_>> {
    let call = entry["type"] == "function_call";
    if !call && !(entry["type"] == "message" && entry["role"] == "assistant") {
        return None;
    }
    let provider = &entry["providerData"];
    let id = provider["messageId"]
        .as_str()
        .filter(|value| !value.is_empty());
    let time = timestamp(&entry["timestamp"]);
    let tool = call
        .then(|| {
            entry["name"]
                .as_str()
                .or_else(|| entry["tool_name"].as_str())
                .and_then(clean_title)
        })
        .flatten();
    let turn = if entry["status"].is_null() || entry["status"] == "completed" {
        [
            &entry["message"]["usage"],
            &provider["usage"],
            &provider["rawUsage"],
        ]
        .into_iter()
        .find(|usage| usage.is_object())
        .and_then(usage_turn)
        .map(|mut turn| {
            turn.time = time;
            turn.model = model_name(&provider["model"])
                .or_else(|| model_name(&provider["requestModelId"]))
                .or_else(|| model_name(&entry["message"]["model"]));
            turn
        })
    } else {
        None
    };
    Some(Response {
        id,
        tool,
        turn,
        time,
    })
}

pub(super) fn usage_turn(usage: &Value) -> Option<Turn> {
    let signed = |keys: &[&str]| keys.iter().find_map(|&name| usage[name].as_i64());
    let first = |keys: &[&str]| signed(keys).unwrap_or(0).max(0) as u64;
    let positive = |keys: &[&str]| {
        keys.iter()
            .filter_map(|&name| usage[name].as_i64())
            .find(|&value| value > 0)
            .unwrap_or(0) as u64
    };
    let cache_read = positive(&[
        "cache_read_input_tokens",
        "cacheReadInputTokens",
        "cacheTokens",
        "prompt_cache_hit_tokens",
        "cached_tokens",
    ]);
    let cache_write = positive(&[
        "cache_creation_input_tokens",
        "cacheCreationInputTokens",
        "cachedWriteTokens",
        "prompt_cache_write_tokens",
    ]);
    let output = first(&["output_tokens", "outputTokens", "completion_tokens"]);
    let reasoning = first(&[
        "completion_thinking_tokens",
        "completionThinkingTokens",
        "reasoningTokens",
    ]);
    let miss = signed(&["cachedMissTokens", "cacheMissTokens"]);
    let mut input = miss.map_or_else(
        || first(&["input_tokens", "inputTokens", "prompt_tokens"]),
        |value| value.max(0) as u64,
    );
    let mut input_debit = 0;
    if miss.is_none()
        && let Some(total) = signed(&["total_tokens", "totalTokens"])
        && input.checked_add(output) == Some(total.max(0) as u64)
    {
        // An inclusive total proves cached input was counted within input.
        input_debit = cache_read.saturating_sub(input);
        input = input.saturating_sub(cache_read);
    }
    let turn = Turn {
        input,
        input_debit,
        output,
        cache_read,
        cache_write,
        reasoning,
        reasoning_separate: true,
        ..Turn::default()
    };
    (turn.total() > 0).then_some(turn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_turn_works_until_its_last_step_and_not_after_its_end() {
        let user = json!({"type":"message","role":"user","content":"Generated prompt"});
        let echo = json!({"type":"message","role":"user","content":"Generated output",
                          "providerData":{"skipRun":true}});
        let reply = json!({"type":"message","role":"assistant","status":"completed"});
        let dropped = json!({"type":"message","role":"assistant","status":"incomplete"});
        let call = json!({"type":"function_call"});
        let result = json!({"type":"function_call_result","status":"completed"});
        let thought = json!({"type":"reasoning"});
        let end = json!({"type":"acp-terminal-state","stopReason":"cancelled"});
        let title = json!({"type":"ai-title","aiTitle":"Generated title"});
        for (rows, expected) in [
            (vec![&title, &echo], None),
            (vec![&user], Some(State::Running)),
            (vec![&user, &reply, &title, &echo], Some(State::Idle)),
            (vec![&user, &reply, &user], Some(State::Running)),
            (vec![&user, &dropped], Some(State::Running)),
            // The text before a tool call is a finished reply too.
            (vec![&user, &reply, &call], Some(State::Running)),
            (vec![&user, &reply, &call, &result], Some(State::Running)),
            (vec![&user, &reply, &thought], Some(State::Running)),
            (vec![&call, &result, &reply], Some(State::Idle)),
            (vec![&call, &end], Some(State::Idle)),
            // A cancelled tool answers late, but only a new step starts another turn.
            (vec![&call, &end, &result], Some(State::Idle)),
            (vec![&call, &end, &result, &call], Some(State::Running)),
            (vec![&call, &end, &user, &result], Some(State::Running)),
        ] {
            let lines: Vec<_> = rows.iter().map(|row| row.to_string()).collect();
            let state = state(lines.iter().map(String::as_bytes));
            assert_eq!(state, expected, "{lines:?}");
        }
    }
}
