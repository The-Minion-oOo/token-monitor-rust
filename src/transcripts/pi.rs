use super::{Turn, clean_title, model_name};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Operation {
    ToolUsage,
    CompactionSummary,
    BranchSummary,
    CacheWarm,
    Usage,
}

impl Operation {
    pub fn label(self) -> &'static str {
        match self {
            Self::ToolUsage => "Tool usage",
            Self::CompactionSummary => "Compaction summary",
            Self::BranchSummary => "Branch summary",
            Self::CacheWarm => "Cache warm",
            Self::Usage => "Usage",
        }
    }
}

pub(super) fn prompt(entry: &Value) -> Option<String> {
    let message = &entry["message"];
    if entry["type"] != "message" || message["role"] != "user" {
        return None;
    }
    if let Some(text) = message["content"].as_str() {
        return clean_title(&text[..text.floor_char_boundary(text.len().min(512))]);
    }
    let parts = message["content"].as_array()?;
    let mut text = String::new();
    let mut images = 0;
    for part in parts {
        if part["type"] == "image" {
            images += 1;
        }
        if part["type"] == "text"
            && let Some(part) = part["text"].as_str().filter(|part| !part.trim().is_empty())
        {
            let end = part.floor_char_boundary(part.len().min(512 - text.len()));
            text.push_str(&part[..end]);
            if text.len() == 512 {
                break;
            }
            text.push(' ');
        }
    }
    clean_title(&text).or_else(|| match images {
        0 => None,
        1 => Some("[image]".to_owned()),
        _ => Some(format!("[{images} images]")),
    })
}

pub(super) fn turn(entry: &Value) -> Option<Turn> {
    let message = &entry["message"];
    let (usage, model, operation) = match entry["type"].as_str()? {
        "message" => match message["role"].as_str()? {
            "assistant" => (&message["usage"], &message["model"], None),
            "toolResult" => (
                &message["usage"],
                &message["model"],
                Some(Operation::ToolUsage),
            ),
            _ => return None,
        },
        kind @ ("compaction" | "branch_summary" | "usage") => {
            let operation = match kind {
                "compaction" => Operation::CompactionSummary,
                "branch_summary" => Operation::BranchSummary,
                _ if entry["kind"] == "cache_warm" => Operation::CacheWarm,
                _ => Operation::Usage,
            };
            (&entry["usage"], &entry["model"], Some(operation))
        }
        _ => return None,
    };
    if !usage.is_object() {
        return None;
    }
    let tokens = |name: &str| usage[name].as_u64().unwrap_or(0);
    let mut names = BTreeSet::new();
    let tools = if operation.is_none() {
        message["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|part| part["type"] == "toolCall")
            .filter_map(|part| part["name"].as_str().and_then(clean_title))
            .filter(|name| names.insert(name.clone()))
            .collect()
    } else {
        Vec::new()
    };
    Some(Turn {
        input: tokens("input"),
        output: tokens("output"),
        cache_read: tokens("cacheRead"),
        cache_write: tokens("cacheWrite"),
        reasoning: usage["reasoning"]
            .as_u64()
            .or_else(|| usage["reasoningTokens"].as_u64())
            .unwrap_or(0),
        operation,
        reported_cost: usage["cost"]["total"]
            .as_f64()
            .filter(|cost| cost.is_finite() && *cost > 0.0),
        model: model_name(model),
        tools,
        ..Turn::default()
    })
}

#[cfg(test)]
mod tests {
    use super::super::{TurnParser, finish_turns};
    use super::Operation;
    use crate::usage::Tool;
    use serde_json::json;

    #[test]
    fn pi_usage_keeps_reported_cost_without_counting_an_extra_reply() {
        let mut parser = TurnParser::default();
        let mut rows = Vec::new();
        for entry in [
            json!({"type":"message", "message":{"role":"user", "content":[{"type":"image"}]}}),
            json!({"type":"message", "message":{
                "role":"assistant", "model":"gpt-5.4",
                "usage":{"input":10, "output":5, "reasoning":3},
                "content":[{"type":"toolCall", "name":"read"}, {"type":"toolCall", "name":"read"}]
            }}),
            json!({"type":"usage", "kind":"cache_warm", "usage":{"cacheRead":2, "cost":{"total":0.01}}}),
            json!({"type":"message", "message":{
                "role":"assistant", "model":"gpt-5.4", "usage":{"input":0, "output":0}
            }}),
        ] {
            parser.push(Tool::Pi, &entry, &mut rows);
        }
        let turns = finish_turns(rows, parser.prompts, true, true);
        assert_eq!(turns.total, 17);
        assert_eq!(turns.groups[0].title.as_deref(), Some("[image]"));
        assert_eq!(turns.groups[0].reply_count, 2);
        assert_eq!(turns.rows[0].reply_number, 1);
        assert_eq!(turns.rows[2].reply_number, 2);
        assert_eq!(turns.rows[0].tools, ["read"]);
        assert_eq!(turns.rows[0].reasoning, 3);
        assert_eq!(turns.rows[1].operation, Some(Operation::CacheWarm));
        assert_eq!(turns.rows[1].reported_cost, Some(0.01));
    }
}
