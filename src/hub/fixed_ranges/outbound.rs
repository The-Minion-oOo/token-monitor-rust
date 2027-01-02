use super::{
    INLINE_BYTES, MAX_DAILY_PAGES, MAX_PAGES, PAGE_BYTES, REQUEST_BYTES, latest_within,
    schema::{Index, Key, Kind, Range, RangeEntry, Row, day_keys},
};
use crate::history::{SessionDay, SessionFacts};
use crate::hub::projects::{Project, ProjectReport, shared_model};
use crate::scanner_report::{Counters, Tokens};
use crate::session_activity::{Context, PromptCache, Setup, State};
use crate::transcripts::SharedTitles;
use crate::usage::{ByTool, Tool, empty_tool_counts};
use axum::body::Bytes;
use chrono::{DateTime, Datelike, NaiveDate, SecondsFormat};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const MAX_SAFE_COUNT: u64 = (1 << 53) - 1;
// The pinned Javis Hub expands sparse session rows to its normalized shape.
const NORMALIZED_ROW_RESERVE: usize = 1024;

#[derive(PartialEq, Eq)]
pub(crate) struct RangeUpload {
    pub revision: String,
    pub bodies: Vec<Bytes>,
}

#[derive(PartialEq, Eq)]
pub(crate) struct SessionUploads {
    pub named: Option<RangeUpload>,
    pub daily: Option<RangeUpload>,
    pub omitted: [usize; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BuildError {
    Unavailable,
    TooLarge,
}

type TitlesByIdentity<'a> = BTreeMap<(Tool, [u8; 32]), &'a str>;

/// What the person chose to send with the usage of each session.
#[derive(Clone, Copy, Default)]
pub(crate) struct Choices<'a> {
    pub titles: Option<&'a SharedTitles>,
    /// Times, models, costs and the session that started another.
    pub details: bool,
    /// Names of projects, with the usage of each.
    pub projects: bool,
}

/// What a session says about its turn and its last request, as far as that is known.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct TurnState {
    pub state: State,
    pub finished: bool,
    /// When its app said so. Without it, its log did.
    pub seen_ms: Option<i64>,
    pub context: Option<Context>,
    pub setup: Setup,
    pub cache: Option<PromptCache>,
}

pub(crate) type TurnStates = BTreeMap<(Tool, [u8; 32]), TurnState>;

impl TurnState {
    /// Whether it says that a turn runs, waits or is over.
    pub(crate) fn has_turn(&self) -> bool {
        self.finished || self.state != State::Idle || self.seen_ms.is_some()
    }

    fn add_to(&self, row: &mut Value, tool: Tool) {
        if let Some(context) = self.context {
            row["contextTokens"] = context.tokens.into();
            row["contextWindow"] = context.window.into();
        }
        if let Some(model) = &self.setup.model {
            row["latestModel"] = shared_model(model).into();
        }
        if let Some(effort) = &self.setup.effort {
            row["reasoningEffort"] = effort.as_str().into();
        }
        if let Some(cache) = self.cache
            && let Some(at) = DateTime::from_timestamp_millis(cache.used_ms)
        {
            let at = at.to_rfc3339_opts(SecondsFormat::Millis, true);
            row["promptCache"] = json!({"observedAt": at, "ttlSeconds": cache.seconds});
        }
        if self.finished {
            row["turnEnded"] = true.into();
        } else if self.state != State::Idle {
            row["turnEnded"] = false.into();
        }
        if tool == Tool::Codex && self.state == State::Waiting {
            row["waitingForInput"] = true.into();
        }
        if let Some(at) = self.seen_ms.and_then(DateTime::from_timestamp_millis) {
            let state = match self.state {
                State::Idle => "idle",
                State::Running => "running",
                State::Waiting => "waiting",
            };
            let at = at.to_rfc3339_opts(SecondsFormat::Millis, true);
            row["liveActivity"] = json!({"state": state, "observedAt": at});
        }
    }
}

/// Adds the sessions and the projects of today and this month to the totals of a device. Returns
/// how many sessions are left out of each, or `None` where they aren't known.
pub(crate) fn add_to_totals(
    summary: &mut Value,
    device: &str,
    today: &SessionDay,
    prior: &[SessionDay],
    states: &TurnStates,
    choices: Choices<'_>,
) -> [Option<u64>; 2] {
    let encoder = Encoder {
        device,
        titles: TitlesByIdentity::new(),
        details: choices.details,
        projects: choices.projects,
    };
    let date = today.totals.day;
    let states = states.iter().filter(|_| choices.details);
    let states: BTreeMap<_, _> = states
        .map(|((tool, identity), state)| {
            let id = encoder.session_id(*tool, identity);
            (format!("{}:{id}", tool.id()), (*tool, state))
        })
        .collect();
    let mut room = INLINE_BYTES;
    [("today", date), ("month", date.with_day(1).unwrap_or(date))].map(|(period, start)| {
        let days = prior.iter().filter(|day| day.totals.day >= start);
        if !summary["periods"][period].is_object()
            || days.clone().count() as i64 != (date - start).num_days()
        {
            return None;
        }
        let (_, rows, _) = encoder.encode(Key::Date(date), days.chain([today])).ok()?;
        let mut sessions = Vec::new();
        let mut projects = ProjectReport::default();
        for Row(_, kind, key, mut row) in rows {
            match kind {
                Kind::Sessions => {
                    if let Some((tool, state)) = states.get(&key) {
                        state.add_to(&mut row, *tool);
                    }
                    sessions.push((key, row));
                }
                Kind::Projects => projects.add_rows([(key.as_str(), &row)]),
            }
        }
        if choices.projects {
            crate::hub_wire::add_recent_projects(summary, period, &projects, choices.details);
        }
        let (rows, omitted) = latest_within(sessions, &mut room);
        summary["periods"][period]["sessions"] = rows.into();
        Some(omitted)
    })
}

struct Encoder<'a> {
    device: &'a str,
    titles: TitlesByIdentity<'a>,
    details: bool,
    projects: bool,
}

impl SessionUploads {
    pub(crate) fn prepare(
        device: &str,
        observed_at: &str,
        today: &SessionDay,
        prior: &[SessionDay],
        connection: uuid::Uuid,
        choices: Choices<'_>,
    ) -> Result<Self, BuildError> {
        let date = today.totals.day;
        let mut days = BTreeMap::new();
        for day in prior.iter().chain([today]) {
            if day.totals.day > date || days.insert(day.totals.day, day).is_some() {
                return Err(BuildError::Unavailable);
            }
        }
        let titles = choices
            .titles
            .map(|titles| titles_for_sessions(titles, days.values().copied()))
            .unwrap_or_default();
        if choices.titles.is_some() && titles.is_empty() {
            return Err(BuildError::Unavailable);
        }
        let encoder = Encoder {
            device,
            titles,
            details: choices.details,
            projects: choices.projects,
        };
        let named_windows = Range::ALL
            .into_iter()
            .map(|range| {
                let (start, end) = range.window(date)?;
                Some((Key::Named(range), start, end))
            })
            .collect::<Option<Vec<_>>>();
        let named = named_windows
            .ok_or(BuildError::Unavailable)
            .and_then(|windows| {
                RangeUpload::encode_windows(
                    &encoder,
                    (observed_at, connection),
                    &days,
                    windows.into_iter(),
                    MAX_PAGES,
                )
            });
        let daily =
            if day_keys(date).count() == 31 && day_keys(date).all(|day| days.contains_key(&day)) {
                RangeUpload::encode_windows(
                    &encoder,
                    (observed_at, connection),
                    &days,
                    day_keys(date).map(|day| (Key::Date(day), day, day)),
                    MAX_DAILY_PAGES,
                )
            } else {
                Err(BuildError::Unavailable)
            };
        if let (Err(named), Err(daily)) = (&named, &daily) {
            return Err(
                if *named == BuildError::TooLarge || *daily == BuildError::TooLarge {
                    BuildError::TooLarge
                } else {
                    BuildError::Unavailable
                },
            );
        }
        let omitted = if daily.is_ok() {
            let month = date.with_day(1).ok_or(BuildError::Unavailable)?;
            [
                today.sessions.len(),
                days.range(month..=date)
                    .flat_map(|(_, day)| &day.sessions)
                    .map(|session| (session.tool, session.identity))
                    .collect::<BTreeSet<_>>()
                    .len(),
            ]
        } else {
            [0, 0]
        };
        Ok(Self {
            named: named.ok(),
            daily: daily.ok(),
            omitted,
        })
    }

    pub(crate) fn bind(&self, salt: uuid::Uuid, generation: Option<u64>) -> Option<Self> {
        let named = self
            .named
            .as_ref()
            .and_then(|plan| plan.bind(salt, generation));
        let daily = self
            .daily
            .as_ref()
            .and_then(|plan| plan.bind(salt, generation));
        (named.is_some() || daily.is_some()).then_some(Self {
            named,
            daily,
            omitted: self.omitted,
        })
    }
}

impl RangeUpload {
    fn encode_windows(
        encoder: &Encoder<'_>,
        (observed_at, connection): (&str, uuid::Uuid),
        all_days: &BTreeMap<NaiveDate, &SessionDay>,
        windows: impl Iterator<Item = (Key, NaiveDate, NaiveDate)>,
        page_limit: usize,
    ) -> Result<Self, BuildError> {
        let mut index = Index::new();
        let mut pages = Vec::new();
        for (key, start, end) in windows {
            let days = all_days.range(start..=end).map(|(_, day)| *day);
            let first_page = pages.len();
            let expected_days = (end - start).num_days() + 1;
            if days.clone().count() as i64 != expected_days {
                return Err(BuildError::Unavailable);
            }
            let (totals, rows, projects) = encoder.encode(key, days)?;
            let sessions = rows.len() - projects;
            pack(rows, &mut pages, page_limit)?;
            index.insert(
                key,
                RangeEntry {
                    start: start.to_string(),
                    end: end.to_string(),
                    totals,
                    sessions,
                    projects,
                    first_page,
                    page_count: pages.len() - first_page,
                },
            );
        }

        let mut digest = Sha256::new();
        digest.update(b"token-monitor-rust/fixed-range-sender\0");
        digest.update(connection.as_bytes());
        digest.update(encoder.device.as_bytes());
        digest.update(b"\0");
        digest.update(observed_at.as_bytes());
        let index_bytes = serde_json::to_vec(&index).map_err(|_| BuildError::Unavailable)?;
        digest.update(&index_bytes);
        for rows in &pages {
            digest.update(serde_json::to_vec(rows).map_err(|_| BuildError::Unavailable)?);
        }
        let revision = format!("{:x}", digest.finalize());
        let page_count = pages.len();
        if page_count == 0 {
            pages.push(Vec::new());
        }
        let mut bodies = Vec::with_capacity(pages.len());
        for (page, rows) in pages.into_iter().enumerate() {
            let mut body =
                json!({"revision":revision, "observedAt":observed_at, "page":page, "rows":rows});
            if page == 0 {
                body["ranges"] =
                    serde_json::to_value(&index).map_err(|_| BuildError::Unavailable)?;
                body["totalPages"] = page_count.into();
            }
            let bytes = serde_json::to_vec(&body).map_err(|_| BuildError::Unavailable)?;
            if bytes.len() > REQUEST_BYTES {
                return Err(BuildError::TooLarge);
            }
            bodies.push(bytes.into());
        }
        Ok(Self { revision, bodies })
    }

    fn bind(&self, salt: uuid::Uuid, generation: Option<u64>) -> Option<Self> {
        let mut digest = Sha256::new();
        digest.update(b"token-monitor-rust/session-title-publication\0");
        digest.update(salt.as_bytes());
        digest.update(generation.unwrap_or_default().to_le_bytes());
        digest.update(self.revision.as_bytes());
        let revision = format!("{:x}", digest.finalize());
        let bodies = self
            .bodies
            .iter()
            .map(|bytes| {
                let mut body: Value = serde_json::from_slice(bytes).ok()?;
                body["revision"] = revision.as_str().into();
                if let Some(generation) = generation {
                    body["sessionTitleSyncGeneration"] = generation.into();
                }
                let body = serde_json::to_vec(&body).ok()?;
                (body.len() <= REQUEST_BYTES).then(|| body.into())
            })
            .collect::<Option<_>>()?;
        Some(Self { revision, bodies })
    }
}

fn titles_for_sessions<'a, 'day>(
    names: &'a SharedTitles,
    days: impl Iterator<Item = &'day SessionDay>,
) -> TitlesByIdentity<'a> {
    let mut matched = BTreeMap::new();
    for session in days.flat_map(|day| &day.sessions) {
        if let Some(key) = session.title_key
            && let Some(name) = names.get(&key)
        {
            let record = matched
                .entry(key)
                .or_insert(Some(((session.tool, session.identity), name.as_str())));
            if record.is_some_and(|((_, identity), _)| identity != session.identity) {
                *record = None;
            }
        }
    }
    matched.into_values().flatten().collect()
}

/// One session over the days of a window.
struct SessionTotal<'a> {
    tokens: u64,
    usd: f64,
    unpriced: u64,
    started_ms: Option<i64>,
    last: &'a SessionFacts,
    models: BTreeMap<String, u64>,
    project: Option<&'a str>,
    /// Unless a day doesn't say which kinds its tokens are.
    kinds: Option<Tokens>,
    calls: Option<u64>,
    timed: Counters,
}

impl<'a> SessionTotal<'a> {
    fn new(facts: &'a SessionFacts) -> Self {
        Self {
            tokens: 0,
            usd: 0.0,
            unpriced: 0,
            started_ms: None,
            last: facts,
            models: BTreeMap::new(),
            project: None,
            kinds: Some(Tokens::default()),
            calls: None,
            timed: Counters::default(),
        }
    }

    /// Adds a day. The days come in order.
    fn add(&mut self, tokens: u64, facts: &'a SessionFacts) -> Result<(), BuildError> {
        add(&mut self.tokens, tokens)?;
        add(&mut self.unpriced, facts.unpriced.min(tokens))?;
        self.usd += facts.usd;
        self.started_ms = self.started_ms.into_iter().chain(facts.started_ms).min();
        if facts.last_active_ms >= self.last.last_active_ms {
            self.last = facts;
        }
        self.project = facts.project.as_deref().or(self.project);
        for (model, tokens) in &facts.models {
            add(self.models.entry(shared_model(model)).or_default(), *tokens)?;
        }
        self.kinds = self.kinds.zip(facts.kinds).and_then(|(mut all, more)| {
            all.add(more).ok()?;
            Some(all)
        });
        self.calls = match (self.calls, facts.calls) {
            (Some(calls), Some(more)) => calls.checked_add(more),
            (calls, more) => calls.or(more),
        };
        self.timed.add(facts.timed);
        Ok(())
    }
}

impl Encoder<'_> {
    /// An ID that says nothing about the session, and stays the same for this device.
    fn session_id(&self, tool: Tool, identity: &[u8; 32]) -> String {
        let mut digest = Sha256::new();
        digest.update(b"token-monitor-rust/shared-session\0");
        digest.update(self.device.as_bytes());
        digest.update(b"\0");
        digest.update(tool.id().as_bytes());
        digest.update(b"\0");
        digest.update(identity);
        format!("{:x}", digest.finalize())
    }

    fn add_details(&self, row: &mut Value, tool: Tool, session: &SessionTotal<'_>) {
        row["costUsd"] = json!(session.usd);
        row["unpricedTokens"] = session.unpriced.into();
        row["models"] = json!(session.models);
        for (field, ms) in [
            ("startedAt", session.started_ms),
            ("lastUsedAt", session.last.last_active_ms),
        ] {
            if let Some(at) = ms.and_then(DateTime::from_timestamp_millis) {
                row[field] = at.to_rfc3339_opts(SecondsFormat::Millis, true).into();
            }
        }
        if let Some(calls) = session.calls {
            row["messageCount"] = calls.into();
        }
        if let Some(kinds) = session
            .kinds
            .filter(|kinds| kinds.total() == session.tokens)
        {
            row["inputTokens"] = kinds.input.into();
            row["outputTokens"] = (kinds.output + kinds.reasoning).into();
            row["cacheReadTokens"] = kinds.cache_read.into();
            row["cacheWriteTokens"] = kinds.cache_write.into();
            row["reasoningTokens"] = kinds.reasoning.into();
        }
        let timed = [
            session.timed.timed_output_tokens,
            session.timed.total_duration_ms,
        ];
        if let [Ok(tokens @ 1..=MAX_SAFE_COUNT), Ok(ms @ 1..=MAX_SAFE_COUNT)] =
            timed.map(u64::try_from)
        {
            row["timedOutputTokens"] = tokens.into();
            row["timedDurationMs"] = ms.into();
        }
        if let Some(parent) = &session.last.parent {
            row["parentClient"] = tool.id().into();
            row["parentSessionId"] = self.session_id(tool, parent).into();
        }
    }

    /// The totals of a window and its rows. The last of them are as many projects as returned.
    fn encode<'a>(
        &self,
        key: Key,
        days: impl Iterator<Item = &'a SessionDay>,
    ) -> Result<(Value, Vec<Row>, usize), BuildError> {
        let mut clients = empty_tool_counts::<u64>();
        let mut sessions = BTreeMap::new();
        for day in days {
            for (total, count) in clients.iter_mut().zip(day.totals.tokens) {
                add(total, count)?;
            }
            for session in &day.sessions {
                sessions
                    .entry((session.tool, session.identity))
                    .or_insert_with(|| SessionTotal::new(&session.facts))
                    .add(session.tokens, &session.facts)?;
            }
        }

        let mut accounted = empty_tool_counts::<u64>();
        let mut unpriced = clients;
        let mut costs = empty_tool_counts::<f64>();
        let mut models = BTreeMap::new();
        let mut projects = ProjectReport::default();
        let mut rows = Vec::with_capacity(sessions.len());
        for ((tool, source_id), session) in sessions {
            let index = tool.index();
            let count = &mut accounted[index];
            add(count, session.tokens)?;
            if *count > clients[index] {
                return Err(BuildError::Unavailable);
            }
            unpriced[index] -= session.tokens - session.unpriced;
            costs[index] += session.usd;
            for (model, tokens) in &session.models {
                add(models.entry(model.clone()).or_default(), *tokens)?;
            }
            let id = self.session_id(tool, &source_id);
            let mut row = json!({
                "client": tool.id(), "sessionId": id, "totalTokens": session.tokens,
                "unpricedTokens": session.tokens,
            });
            if self.details {
                self.add_details(&mut row, tool, &session);
            }
            if let Some(&title) = self.titles.get(&(tool, source_id)) {
                row["title"] = title.into();
            }
            if self.projects
                && let Some(mut project) = session.project.and_then(Project::of)
            {
                row["projectId"] = project.key().into();
                row["projectLabel"] = project.label.as_str().into();
                project.tokens = session.tokens;
                project.unpriced_tokens = session.tokens;
                project.clients.insert(tool.id().to_owned(), session.tokens);
                if self.details {
                    project.cost_usd = session.usd;
                    project.unpriced_tokens = session.unpriced;
                    project.models = session.models;
                }
                projects.add(project);
            }
            rows.push(Row(key, Kind::Sessions, format!("{}:{id}", tool.id()), row));
        }
        if projects.incomplete {
            return Err(BuildError::TooLarge);
        }
        let count = projects.rows.len();
        rows.extend(
            (projects.rows.into_iter()).map(|(id, row)| Row(key, Kind::Projects, id, json!(row))),
        );
        if !self.details {
            unpriced = clients;
        }
        let mut sums = [0; 2];
        for (sum, counts) in sums.iter_mut().zip([&clients, &unpriced]) {
            for tokens in counts {
                add(sum, *tokens)?;
            }
        }
        let used = |counts: &ByTool<u64>| -> serde_json::Map<String, Value> {
            let counts = Tool::ALL.into_iter().zip(counts);
            let counts = counts.filter(|(_, tokens)| **tokens > 0);
            counts
                .map(|(tool, &tokens)| (tool.id().to_owned(), tokens.into()))
                .collect()
        };
        let priced: BTreeMap<_, _> = (Tool::ALL.into_iter().zip(costs))
            .filter(|(_, usd)| *usd > 0.0)
            .map(|(tool, usd)| (tool.id(), usd))
            .collect();
        let mut totals = json!({
            "totalTokens": sums[0], "unpricedTokens": sums[1],
            "clients": used(&clients), "clientUnpricedTokens": used(&unpriced),
        });
        if self.details {
            totals["costUsd"] = json!(costs.iter().sum::<f64>());
            totals["clientCosts"] = json!(priced);
            totals["models"] = json!(models);
        }
        Ok((totals, rows, count))
    }
}

fn add(total: &mut u64, value: u64) -> Result<(), BuildError> {
    *total = total
        .checked_add(value)
        .filter(|&sum| sum <= MAX_SAFE_COUNT)
        .ok_or(BuildError::TooLarge)?;
    Ok(())
}

fn pack(rows: Vec<Row>, pages: &mut Vec<Vec<Row>>, page_limit: usize) -> Result<(), BuildError> {
    let mut page = Vec::new();
    let mut bytes = 2;
    for row in rows {
        let size = serde_json::to_vec(&row)
            .map_err(|_| BuildError::Unavailable)?
            .len()
            + NORMALIZED_ROW_RESERVE;
        if size + 2 > PAGE_BYTES {
            return Err(BuildError::TooLarge);
        }
        if bytes + usize::from(!page.is_empty()) + size > PAGE_BYTES {
            push_page(pages, std::mem::take(&mut page), page_limit)?;
            bytes = 2;
        }
        bytes += usize::from(!page.is_empty()) + size;
        page.push(row);
    }
    if !page.is_empty() {
        push_page(pages, page, page_limit)?;
    }
    Ok(())
}

fn push_page(
    pages: &mut Vec<Vec<Row>>,
    page: Vec<Row>,
    page_limit: usize,
) -> Result<(), BuildError> {
    if pages.len() >= page_limit {
        return Err(BuildError::TooLarge);
    }
    pages.push(page);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{DailyTotal, SessionCount};
    use chrono::{Days, NaiveDate};

    fn day(date: NaiveDate, tokens: u64) -> SessionDay {
        let mut totals = empty_tool_counts();
        totals[Tool::Claude.index()] = tokens;
        SessionDay {
            totals: DailyTotal::new(date, totals),
            sessions: (tokens > 0)
                .then_some(SessionCount {
                    tool: Tool::Claude,
                    identity: [7; 32],
                    title_key: None,
                    tokens,
                    facts: SessionFacts {
                        unpriced: tokens,
                        ..SessionFacts::default()
                    },
                })
                .into_iter()
                .collect(),
        }
    }

    #[test]
    fn same_session_has_only_the_tokens_for_each_complete_date_window() {
        let date = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let today = day(date, 3);
        let prior = (1..=29)
            .rev()
            .map(|i| {
                day(
                    date.checked_sub_days(Days::new(i)).unwrap(),
                    if i == 1 { 7 } else { 0 },
                )
            })
            .collect::<Vec<_>>();
        let stamp = "2026-12-14T18:00:00.000Z";
        let connection = uuid::Uuid::nil();
        let legacy = SessionUploads::prepare(
            "generated",
            stamp,
            &today,
            &prior,
            connection,
            Choices::default(),
        )
        .unwrap();
        assert!(legacy.daily.is_none());
        let first = legacy.named.unwrap();
        let repeat = SessionUploads::prepare(
            "generated",
            stamp,
            &today,
            &prior,
            connection,
            Choices::default(),
        )
        .unwrap()
        .named
        .unwrap();
        assert_eq!(first.revision, repeat.revision);
        assert!(first.bodies == repeat.bodies);
        let pages = first
            .bodies
            .iter()
            .map(|bytes| serde_json::from_slice::<Value>(bytes).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(pages[0]["ranges"]["week"]["totals"]["totalTokens"], 3);
        assert_eq!(pages[0]["ranges"]["yesterday"]["totals"]["totalTokens"], 7);
        assert_eq!(pages[0]["ranges"]["last30"]["totals"]["totalTokens"], 10);
        assert_eq!(pages[0]["rows"][0][2], pages[1]["rows"][0][2]);
        assert_eq!(pages[3]["rows"][0][3]["totalTokens"], 10);
        assert!(
            pages
                .iter()
                .all(|page| page["rows"][0][3]["title"].is_null())
        );
        assert!(matches!(
            SessionUploads::prepare(
                "generated",
                stamp,
                &today,
                &prior[1..],
                connection,
                Choices::default()
            ),
            Err(BuildError::Unavailable)
        ));
    }
}
