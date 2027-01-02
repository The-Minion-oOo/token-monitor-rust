//! What a Hub gets of the sessions of today and this month. Titles and folders stay out.

use super::Session;
use crate::hub::fixed_ranges::{
    INLINE_BYTES, latest_within, say_omitted, session_identity, shared_session_id,
};
use chrono::{DateTime, SecondsFormat};
use serde_json::{Value, json};

/// A session under an identifier that says nothing about it, the same that the app gives it.
pub(super) fn row(device: &str, session: Session) -> (String, Value) {
    let shown = session.shown;
    let tool = shown.tool.id();
    let id = |id: &str| shared_session_id(device, shown.tool, &session_identity(id));
    let own = id(&session.id);
    let kinds = shown.tokens;
    let mut row = json!({
        "client": tool, "sessionId": own, "totalTokens": kinds.total(),
        "inputTokens": kinds.input, "outputTokens": kinds.output + kinds.reasoning,
        "cacheReadTokens": kinds.cache_read, "cacheWriteTokens": kinds.cache_write,
        "reasoningTokens": kinds.reasoning, "costUsd": shown.cost,
        "unpricedTokens": shown.unpriced, "models": session.models,
    });
    for (field, ms) in [
        ("startedAt", session.started_ms),
        ("lastUsedAt", Some(shown.last_ms)),
    ] {
        if let Some(at) = ms.and_then(DateTime::from_timestamp_millis) {
            row[field] = at.to_rfc3339_opts(SecondsFormat::Millis, true).into();
        }
    }
    if let Some(calls) = shown.calls {
        row["messageCount"] = calls.into();
    }
    let timed = shown.timed;
    if let [Ok(tokens @ 1..), Ok(ms @ 1..)] =
        [timed.timed_output_tokens, timed.total_duration_ms].map(u64::try_from)
    {
        row["timedOutputTokens"] = tokens.into();
        row["timedDurationMs"] = ms.into();
    }
    if let Some(parent) = session.parent {
        row["parentClient"] = tool.into();
        row["parentSessionId"] = id(&parent).into();
    }
    (format!("{tool}:{own}"), row)
}

/// Adds the latest that fit to an update.
pub(in crate::agent) fn add(update: &mut Value, rows: [Vec<(String, Value)>; 2]) {
    let mut room = INLINE_BYTES;
    for (period, rows) in ["today", "month"].into_iter().zip(rows) {
        let (rows, omitted) = latest_within(rows, &mut room);
        update["periods"][period]["sessions"] = rows.into();
        say_omitted(update, period, omitted);
    }
}
