use super::{
    Fault, MAX_DAILY_PAGES, PAGE_BYTES, REQUEST_BYTES, STORE_BYTES, Snapshot, View,
    schema::{Index, Key, Kind, Range, RangeEntry, Row},
};
use crate::hub::{devices, projects::ProjectReport};
use chrono::Datelike;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;
use std::sync::Arc;

const COSTS: &[&str] = &["costUsd", "clientCosts", "modelCosts", "clientModelCosts"];
const SESSION_SUMS: &[&str] = &[
    "totalTokens",
    "costUsd",
    "unpricedTokens",
    "messageCount",
    "inputTokens",
    "outputTokens",
    "cacheReadTokens",
    "cacheWriteTokens",
    "reasoningTokens",
    "timedOutputTokens",
    "timedDurationMs",
    "models",
    "providers",
    "modelCosts",
];

pub(super) fn prepare(snapshot: &Snapshot) -> Result<View, Fault> {
    snapshot.check_details()?;
    let today = snapshot.observed.day;
    let mut index = Index::new();
    let mut pages = Vec::new();
    let mut bytes = 0;
    for range in Range::ALL {
        let (start, end) = range.window(today).ok_or(Fault::Malformed)?;
        let key = Key::Named(range);
        let first_page = pages.len();
        let (totals, sessions, projects) =
            merge_range(snapshot, Key::Date(start)..=Key::Date(end))?;
        let session_count = sessions.len();
        let project_count = projects.rows.len();
        let rows = sessions
            .into_iter()
            .map(|(id, mut row)| {
                if let Some(row) = row.as_object_mut() {
                    for field in IDENTITIES {
                        if row.get(field).is_some_and(Value::is_null) {
                            row.remove(field);
                        }
                    }
                }
                Row(key, Kind::Sessions, id, row)
            })
            .chain(
                projects
                    .rows
                    .into_iter()
                    .map(|(id, row)| Row(key, Kind::Projects, id, json!(row))),
            );
        pack(rows, &mut pages, &mut bytes, STORE_BYTES - snapshot.bytes)?;
        let page_count = pages.len() - first_page;
        if page_count > MAX_DAILY_PAGES {
            return Err(Fault::TooLarge);
        }
        index.insert(
            key,
            RangeEntry {
                start: start.to_string(),
                end: end.to_string(),
                totals: totals.into(),
                sessions: session_count,
                projects: project_count,
                first_page,
                page_count,
            },
        );
    }
    let index_bytes = serde_json::to_vec(&index)
        .map_err(|_| Fault::Malformed)?
        .len();
    bytes += index_bytes;
    if index_bytes > REQUEST_BYTES || bytes + snapshot.bytes > STORE_BYTES {
        return Err(Fault::TooLarge);
    }
    Ok(View {
        index: Arc::new(index),
        pages,
        bytes,
        omitted_sessions: [
            snapshot.index[&Key::Date(today)].sessions,
            month_sessions(snapshot)?
                .map(|(key, _)| key)
                .collect::<BTreeSet<_>>()
                .len(),
        ],
        titles: Arc::new(
            month_sessions(snapshot)?
                .filter_map(|(key, row)| Some((key.clone(), row.get("title")?.clone())))
                .collect(),
        ),
    })
}

fn month_sessions(snapshot: &Snapshot) -> Result<impl Iterator<Item = (&String, &Value)>, Fault> {
    let today = snapshot.observed.day;
    let start = today.with_day(1).ok_or(Fault::Malformed)?;
    let days = snapshot.index.range(Key::Date(start)..=Key::Date(today));
    let pages = days.flat_map(|(_, entry)| {
        &snapshot.pages[entry.first_page..entry.first_page + entry.page_count]
    });
    let rows = pages.flat_map(|page| page.iter());
    Ok(rows.filter_map(|Row(_, kind, key, row)| (*kind == Kind::Sessions).then_some((key, row))))
}

type RangeValues = (Map<String, Value>, BTreeMap<String, Value>, ProjectReport);

pub(super) fn merge_range(
    snapshot: &Snapshot,
    keys: RangeInclusive<Key>,
) -> Result<RangeValues, Fault> {
    let mut totals = Map::new();
    let mut sessions = BTreeMap::<String, Value>::new();
    let mut projects = ProjectReport::default();
    let mut components = true;
    let mut throughput = true;
    for (_, entry) in snapshot.index.range(keys) {
        let source = entry.totals.as_object().ok_or(Fault::Malformed)?;
        components &= entry.totals["capabilities"]["tokenComponents"] == true;
        throughput &= entry.totals["capabilities"]["throughput"] == true;
        for (name, value) in source {
            if name != "capabilities" {
                add(&mut totals, name, value, COSTS.contains(&name.as_str()))?;
            }
        }
        for Row(_, kind, id, value) in snapshot.pages
            [entry.first_page..entry.first_page + entry.page_count]
            .iter()
            .flat_map(|page| page.iter())
        {
            match kind {
                Kind::Sessions => {
                    if let Some(existing) = sessions.get_mut(id) {
                        merge_session(existing, value)?;
                    } else {
                        let mut row = value.clone();
                        let fields = row.as_object_mut().ok_or(Fault::Malformed)?;
                        for field in IDENTITIES {
                            fields.remove(field);
                            merge_identity(fields, value, field);
                        }
                        settle_threads(fields);
                        if fields.get("archived") != Some(&Value::Bool(true)) {
                            fields.remove("archived");
                        }
                        sessions.insert(id.clone(), row);
                    }
                }
                Kind::Projects => projects.add_rows([(id.as_str(), value)]),
            }
        }
    }
    totals.insert(
        "capabilities".to_owned(),
        json!({"tokenComponents":components,"throughput":throughput}),
    );
    if projects.incomplete {
        return Err(Fault::Malformed);
    }
    Ok((totals, sessions, projects))
}

fn add(
    fields: &mut Map<String, Value>,
    key: &str,
    value: &Value,
    decimal: bool,
) -> Result<(), Fault> {
    if let Some(current) = fields.get_mut(key) {
        devices::add_value(current, value, decimal).ok_or(Fault::Malformed)?;
    } else {
        fields.insert(key.to_owned(), value.clone());
    }
    Ok(())
}

pub(in crate::hub) fn merge_session(existing: &mut Value, added: &Value) -> Result<(), Fault> {
    let current_time = devices::time(&existing["lastUsedAt"]);
    let source_time = devices::time(&added["lastUsedAt"]);
    let current_start = devices::time(&existing["startedAt"]);
    let source_start = devices::time(&added["startedAt"]);
    let had_window = existing["contextWindow"]
        .as_u64()
        .is_some_and(|size| size > 0);
    let matched_project = existing["projectId"] == added["projectId"];
    let archived = existing["archived"] == true && added["archived"] == true;
    let target = existing.as_object_mut().ok_or(Fault::Malformed)?;
    for key in SESSION_SUMS {
        if let Some(value) = added.get(key) {
            add(target, key, value, matches!(*key, "costUsd" | "modelCosts"))?;
        }
    }
    if source_start.is_some() && (current_start.is_none() || source_start < current_start) {
        target.insert("startedAt".into(), added["startedAt"].clone());
    }
    if source_time > current_time {
        target.insert("lastUsedAt".into(), added["lastUsedAt"].clone());
    }
    // The cache belongs to the latest use.
    if (source_time > current_time || !target.contains_key("promptCache"))
        && let Some(cache) = added.get("promptCache")
    {
        target.insert("promptCache".into(), cache.clone());
    }
    if source_time >= current_time {
        for field in ["latestModel", "reasoningEffort"] {
            let new = added.get(field);
            if source_time > current_time || !target.contains_key(field) {
                if let Some(value) = new {
                    target.insert(field.into(), value.clone());
                } else if target.contains_key(field) {
                    target.insert(field.into(), Value::Null);
                }
            } else if new.is_some_and(|new| target.get(field) != Some(new)) {
                target.insert(field.into(), Value::Null);
            }
        }
        for (field, tie_winner) in [("turnEnded", true), ("waitingForInput", false)] {
            if let Some(new) = added[field].as_bool()
                && (source_time > current_time || new == tie_winner || !target.contains_key(field))
            {
                target.insert(field.into(), new.into());
            }
        }
    }
    if added["contextWindow"].as_u64().is_some_and(|size| size > 0)
        && (!had_window || source_time >= current_time)
    {
        target.insert("contextWindow".into(), added["contextWindow"].clone());
        target.insert(
            "contextTokens".into(),
            added.get("contextTokens").cloned().unwrap_or(0.into()),
        );
    }
    if devices::time(&added["liveActivity"]["observedAt"])
        > target
            .get("liveActivity")
            .and_then(|known| devices::time(&known["observedAt"]))
    {
        target.insert("liveActivity".into(), added["liveActivity"].clone());
    }
    for field in ["title", "sessionKind", "projectId"] {
        if target
            .get(field)
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
            && let Some(value) = added.get(field)
        {
            target.insert(field.into(), value.clone());
        }
    }
    if !target.contains_key("parentSessionId") && added.get("parentSessionId").is_some() {
        for field in ["parentSessionId", "parentClient", "t3ParentLink"] {
            if let Some(value) = added.get(field) {
                target.insert(field.into(), value.clone());
            }
        }
    }
    for field in IDENTITIES {
        merge_identity(target, added, field);
    }
    settle_threads(target);
    if !archived {
        target.remove("archived");
    }
    if (matched_project || target.get("projectId") == added.get("projectId"))
        && target
            .get("projectLabel")
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
        && let Some(label) = added.get("projectLabel")
    {
        target.insert("projectLabel".into(), label.clone());
    }
    if added["usageSource"] == "codex-dots-local" {
        target.insert("usageSource".into(), "codex-dots-local".into());
        target.insert("usageCoverage".into(), "observed-only".into());
    }
    Ok(())
}

/// Identities of a session that devices can disagree about.
const IDENTITIES: [&str; 3] = ["nativeSessionId", "t3ThreadId", T3_PARENT];

/// The T3 Code thread on another device that this one works for.
const T3_PARENT: &str = "t3ParentThreadId";

/// The parent belongs to the thread, so a conflict about either one leaves neither.
fn settle_threads(row: &mut Map<String, Value>) {
    let unclear = |field| row.get(field).is_some_and(Value::is_null);
    if unclear("t3ThreadId") || unclear(T3_PARENT) {
        row.insert("t3ThreadId".into(), Value::Null);
        row.insert(T3_PARENT.into(), Value::Null);
    } else if !row.contains_key("t3ThreadId") || row.get(T3_PARENT) == row.get("t3ThreadId") {
        row.remove(T3_PARENT);
    }
}

fn merge_identity(target: &mut Map<String, Value>, source: &Value, field: &str) {
    let Some(id) = source[field].as_str() else {
        return;
    };
    let valid = if field == "nativeSessionId" {
        (source["client"] == "codex" && id.len() == 36)
            .then(|| uuid::Uuid::parse_str(id).ok().map(|id| id.to_string()))
            .flatten()
    } else {
        (id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            && id
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || b":%_.-".contains(&ch)))
        .then(|| id.to_owned())
    };
    let Some(id) = valid else { return };
    match target.get(field) {
        None => {
            target.insert(field.into(), id.into());
        }
        Some(previous) if previous.is_string() && previous.as_str() != Some(id.as_str()) => {
            target.insert(field.into(), Value::Null);
        }
        _ => (),
    }
}

fn pack(
    rows: impl IntoIterator<Item = Row>,
    pages: &mut Vec<Arc<[Row]>>,
    bytes: &mut usize,
    budget: usize,
) -> Result<(), Fault> {
    let mut current = Vec::new();
    let mut page_bytes = 2;
    for row in rows {
        let row_bytes = serde_json::to_vec(&row)
            .map_err(|_| Fault::Malformed)?
            .len();
        if row_bytes + 2 > PAGE_BYTES {
            return Err(Fault::TooLarge);
        }
        if page_bytes + usize::from(!current.is_empty()) + row_bytes > PAGE_BYTES {
            *bytes += page_bytes;
            if *bytes > budget {
                return Err(Fault::TooLarge);
            }
            pages.push(std::mem::take(&mut current).into());
            page_bytes = 2;
        }
        page_bytes += usize::from(!current.is_empty()) + row_bytes;
        current.push(row);
    }
    if !current.is_empty() {
        *bytes += page_bytes;
        if *bytes > budget {
            return Err(Fault::TooLarge);
        }
        pages.push(current.into());
    }
    Ok(())
}

pub(super) fn strip_titles(pages: &mut [Arc<[Row]>]) {
    for page in pages {
        if page
            .iter()
            .any(|Row(_, kind, _, value)| *kind == Kind::Sessions && value.get("title").is_some())
        {
            for Row(_, kind, _, value) in Arc::make_mut(page) {
                if *kind == Kind::Sessions
                    && let Some(row) = value.as_object_mut()
                {
                    row.remove("title");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[test]
    fn conflicting_session_ids_stay_absent_and_live_rows_clear_archived() {
        let first = "11111111-1111-4111-8111-111111111111";
        let second = "22222222-2222-4222-8222-222222222222";
        let mut current = json!({"client":"codex","totalTokens":10,"nativeSessionId":first,
            "t3ThreadId":"first","archived":true});
        let live = json!({"client":"codex","totalTokens":20,"nativeSessionId":second,
            "t3ThreadId":"second"});
        let archived = current.clone();
        merge_session(&mut current, &live).unwrap();
        merge_session(&mut current, &archived).unwrap();
        assert_eq!(current["totalTokens"], 40);
        assert!(current["nativeSessionId"].is_null());
        assert!(current["t3ThreadId"].is_null());
        assert!(current.get("archived").is_none());
    }

    #[test]
    fn a_thread_and_the_one_it_works_for_stay_together() {
        let row = |thread: &str, parent: &str| json!({"client":"codex","totalTokens":10,"t3ThreadId":thread,"t3ParentThreadId":parent});
        let bare = json!({"client":"codex","totalTokens":10,"t3ThreadId":"one"});
        let mut same = bare.clone();
        merge_session(&mut same, &row("one", "far")).unwrap();
        assert_eq!(same["t3ParentThreadId"], "far");
        for other in [row("one", "else"), row("two", "far")] {
            let mut current = row("one", "far");
            merge_session(&mut current, &other).unwrap();
            assert!(current["t3ThreadId"].is_null() && current["t3ParentThreadId"].is_null());
        }
        let mut own = bare;
        merge_session(&mut own, &row("one", "one")).unwrap();
        assert!(own.get("t3ParentThreadId").is_none());
    }

    #[test]
    fn projected_index_respects_the_named_reader_body_limit() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
        let dates: Vec<_> = super::super::schema::day_keys(day).collect();
        let yesterday = dates[29];
        let mut index: Index = dates
            .into_iter()
            .map(|day| {
                (
                    Key::Date(day),
                    RangeEntry {
                        start: day.to_string(),
                        end: day.to_string(),
                        totals: json!({"totalTokens":0}),
                        sessions: 0,
                        projects: 0,
                        first_page: 0,
                        page_count: 0,
                    },
                )
            })
            .collect();
        let models: Map<String, Value> = (0..2600)
            .map(|num| (format!("generated-{num:04}-{}", "m".repeat(212)), 1.into()))
            .collect();
        index.get_mut(&Key::Date(yesterday)).unwrap().totals["models"] = models.into();
        let bytes = serde_json::to_vec(&index).unwrap().len();
        assert!(bytes < REQUEST_BYTES);
        let snapshot = Snapshot {
            observed: super::super::Observation {
                stamp: "2026-12-15T12:00:00Z".into(),
                instant: "2026-12-15T12:00:00Z".parse().unwrap(),
                day,
                projects: true,
            },
            revision: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".into(),
            index: Arc::new(index),
            pages: Vec::new(),
            total_pages: 0,
            title_generation: None,
            bytes,
            legacy: None,
        };
        assert!(matches!(prepare(&snapshot), Err(Fault::TooLarge)));
    }
}
