use super::{Turn, clean_title, model_name, open_local};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

pub(super) fn first_session_id(path: &Path) -> Option<String> {
    let mut line = Vec::new();
    BufReader::new(open_local(path).ok()?.take(64 * 1024))
        .read_until(b'\n', &mut line)
        .ok()?;
    let record: Value =
        serde_json::from_slice(line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&line)).ok()?;
    record["sessionId"].as_str().map(str::to_owned)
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

pub(super) fn timestamp(value: &Value) -> Option<DateTime<Utc>> {
    value
        .as_i64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|stamp| *stamp > 0)
        .and_then(DateTime::from_timestamp_millis)
        .or_else(|| value.as_str()?.parse().ok())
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
