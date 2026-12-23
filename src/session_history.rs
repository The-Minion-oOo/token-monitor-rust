use crate::history::RetainedSessions;
use crate::session_activity::Setup;
use crate::transcripts::{SessionSource, Sources, Transcript};
use crate::usage::{ByTool, Session, Tool, empty_tool_counts, month_start};
use chrono::{DateTime, Datelike, Days, Local, NaiveDate, TimeZone};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SessionRange {
    #[default]
    AllDates,
    Today,
    Yesterday,
    ThisWeek,
    Last7Days,
    ThisMonth,
    Last30Days,
}

impl SessionRange {
    fn includes(self, today: NaiveDate, date: Option<NaiveDate>) -> bool {
        self.bounds(today)
            .is_none_or(|(first, last)| date.is_some_and(|date| (first..=last).contains(&date)))
    }

    pub(crate) fn bounds(self, today: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
        let ago = |days| {
            today
                .checked_sub_days(Days::new(days))
                .unwrap_or(NaiveDate::MIN)
        };
        Some(match self {
            Self::AllDates => return None,
            Self::Today => (today, today),
            Self::Yesterday => today
                .pred_opt()
                .map_or((NaiveDate::MAX, NaiveDate::MIN), |day| (day, day)),
            Self::ThisWeek => (
                ago(u64::from(today.weekday().num_days_from_sunday())),
                today,
            ),
            Self::Last7Days => (ago(6), today),
            Self::ThisMonth => (month_start(today), today),
            Self::Last30Days => (ago(29), today),
        })
    }
}

pub struct IndexedSession {
    pub session: Session,
    pub title: String,
    /// The title came from the source rather than from the tool and project.
    pub titled: bool,
    pub setup: Setup,
    pub review: bool,
    pub activity: String,
    pub transcript: Option<Transcript>,
    day: Option<NaiveDate>,
    haystack: String,
    retained: Vec<(NaiveDate, u64)>,
    /// Usage in each range after `AllDates`. The ranges end on the index's day.
    ranges: Option<RangeUsage>,
}

type RangeUsage = [Option<Box<Session>>; 6];

impl IndexedSession {
    fn new(mut session: Session, source: SessionSource) -> Self {
        let day = local_day(&session);
        let activity = local_time(&session)
            .map(|time| time.format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_else(|| "No activity date".to_owned());
        let provider = session.provider_name();
        let mut metadata = format!("{}\n{}\n", session.tool.name(), session.id);
        if provider != session.tool.name() {
            let _ = writeln!(metadata, "{provider}");
        }
        if let Some(day) = day {
            let _ = writeln!(metadata, "{day}");
        }
        for label in session.projects.iter().chain(session.models.keys()) {
            let _ = writeln!(metadata, "{label}");
        }
        let title = source.title.or_else(|| session.metadata.title.take());
        let titled = title.is_some();
        let title = title.unwrap_or_else(|| default_title(&session));
        let _ = writeln!(metadata, "{title}");
        if source.review {
            let _ = writeln!(metadata, "{}", GroupKind::Reviews.name());
        }
        Self {
            session,
            title,
            titled,
            setup: source.setup,
            review: source.review,
            activity,
            transcript: source.transcript,
            day,
            haystack: metadata.to_lowercase(),
            retained: Vec::new(),
            ranges: None,
        }
    }

    fn in_range(&self, range: SessionRange) -> Option<Option<&Session>> {
        let usage = self
            .ranges
            .as_ref()?
            .get((range as usize).checked_sub(1)?)?;
        Some(usage.as_deref())
    }

    /// The session's usage in the range and the range it covers, which is every
    /// date for sources the scanner does not read.
    pub fn usage(&self, range: SessionRange) -> (&Session, SessionRange) {
        self.in_range(range)
            .flatten()
            .map_or((&self.session, SessionRange::AllDates), |usage| {
                (usage, range)
            })
    }

    pub fn is_retained(&self) -> bool {
        !self.retained.is_empty()
    }

    pub fn coverage(
        &self,
        range: SessionRange,
        today: NaiveDate,
    ) -> Option<(Option<NaiveDate>, u64)> {
        if let Some(usage) = self.in_range(range) {
            return usage.map(|usage| (local_day(usage), usage.total()));
        }
        if !self.is_retained() {
            return range
                .includes(today, self.day)
                .then(|| (self.day, self.session.total()));
        }
        let (start, end) = range
            .bounds(today)
            .map_or((0, self.retained.len()), |(first, last)| {
                (
                    self.retained.partition_point(|(day, _)| *day < first),
                    self.retained.partition_point(|(day, _)| *day <= last),
                )
            });
        if start >= end {
            return None;
        }
        let before = start
            .checked_sub(1)
            .map_or(0, |index| self.retained[index].1);
        let (day, total) = self.retained[end - 1];
        Some((Some(day), total - before))
    }
}

pub(crate) fn local_time(session: &Session) -> Option<DateTime<Local>> {
    Local.timestamp_millis_opt(session.seen_ms()?).single()
}

fn local_day(session: &Session) -> Option<NaiveDate> {
    local_time(session).map(|time| time.date_naive())
}

pub(crate) fn default_title(session: &Session) -> String {
    let provider = session.provider_name();
    if let Some(project) = session.projects.first() {
        return format!("{provider} · {project}");
    }
    let id = session.id.rsplit(['/', '\\']).next().unwrap_or(&session.id);
    format!("{provider} · {id}")
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GroupKind {
    Subagents,
    Reviews,
    GrokBot,
}

impl GroupKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Subagents => "Subagents",
            Self::Reviews => "Codex Auto Review",
            Self::GrokBot => "Grok Bot",
        }
    }
}

/// Several sessions that share one row of the list.
pub struct SessionGroup {
    pub kind: GroupKind,
    /// The newest first, after the session that started the subagents.
    pub members: Vec<usize>,
    pub day: Option<NaiveDate>,
    pub tokens: u64,
    /// What the members used together.
    pub usage: Session,
}

pub struct SessionIndex {
    pub rows: Vec<IndexedSession>,
    /// The row that started each row, for subagents.
    parents: Vec<Option<usize>>,
    pub more_titles: bool,
    pub retained_limited: bool,
    /// The day the scanned ranges end on.
    day: Option<NaiveDate>,
}

#[derive(Clone, Copy, Default)]
pub struct SessionTotals {
    pub tokens: u128,
    pub cost_usd: f64,
    pub unpriced: u128,
    pub has_known_usage: bool,
    pub has_missing_usage: bool,
}

impl SessionTotals {
    fn add(&mut self, row: &IndexedSession, session: &Session, tokens: u64) {
        if !session.usage_available() {
            self.has_missing_usage = true;
            return;
        }
        self.has_known_usage = true;
        self.tokens += u128::from(tokens);
        self.cost_usd += session.local_cost.usd;
        self.unpriced += u128::from(if row.is_retained() {
            tokens
        } else {
            session.local_cost.unpriced
        });
    }
}

pub struct SessionPeriod {
    pub total: SessionTotals,
    pub tools: ByTool<Option<SessionTotals>>,
    /// Groups by the member that stands for them in the list.
    pub groups: BTreeMap<usize, SessionGroup>,
    heads: BTreeMap<usize, usize>,
}

impl SessionPeriod {
    /// The rows of the list for these sessions, with grouped sessions as one row.
    pub fn list_rows(&self, sessions: Vec<usize>) -> Vec<usize> {
        if self.groups.is_empty() {
            return sessions;
        }
        let rows: BTreeSet<_> = sessions
            .into_iter()
            .map(|row| self.heads.get(&row).copied().unwrap_or(row))
            .collect();
        rows.into_iter().collect()
    }
}

impl SessionIndex {
    pub fn new(sessions: Vec<Session>, mut sources: Sources) -> Self {
        let mut index = Self {
            more_titles: false,
            retained_limited: false,
            day: None,
            parents: Vec::new(),
            rows: sessions
                .into_iter()
                .map(|session| {
                    let source = sources
                        .remove(&(session.tool, session.id.clone()))
                        .unwrap_or_default();
                    IndexedSession::new(session, source)
                })
                .collect(),
        };
        index.find_subagents_under_parents();
        index
    }

    /// The day the ranges count back from. After midnight it stays on the scanned day until the
    /// next scan, so no range shows usage from other dates.
    pub fn today(&self, now: NaiveDate) -> NaiveDate {
        self.day.unwrap_or(now)
    }

    fn find_subagents_under_parents(&mut self) {
        let positions: BTreeMap<_, _> = self
            .rows
            .iter()
            .enumerate()
            .map(|(position, row)| ((row.session.tool, row.session.id.as_str()), position))
            .collect();
        let parents: Vec<_> = self
            .rows
            .iter()
            .map(|row| {
                let parent = row.session.metadata.parent.as_deref()?;
                positions.get(&(row.session.tool, parent)).copied()
            })
            .collect();
        let mut found = Vec::new();
        for (child, row) in self.rows.iter().enumerate() {
            let mut seen = BTreeSet::from([child]);
            let mut next = parents[child];
            while let Some(parent) = next.filter(|&parent| seen.insert(parent)) {
                found.push((parent, row.haystack.clone()));
                next = parents[parent];
            }
        }
        for (parent, haystack) in found {
            self.rows[parent].haystack.push_str(&haystack);
        }
        self.parents = parents;
    }

    fn groups(&self, range: SessionRange, today: NaiveDate) -> BTreeMap<usize, SessionGroup> {
        let (mut reviews, mut bots) = (Vec::new(), Vec::new());
        let shown: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .map(|(position, row)| {
                if row.is_retained() || row.coverage(range, today).is_none() {
                    return false;
                }
                if row.review {
                    reviews.push(position);
                } else if row.session.provider_name() == GroupKind::GrokBot.name() {
                    bots.push(position);
                } else {
                    return true;
                }
                false
            })
            .collect();
        let mut children = BTreeMap::<usize, Vec<usize>>::new();
        for position in (0..self.parents.len()).filter(|&position| shown[position]) {
            let mut seen = BTreeSet::from([position]);
            let mut root = position;
            while let Some(parent) = self.parents[root].filter(|&parent| shown[parent]) {
                if !seen.insert(parent) {
                    root = position;
                    break;
                }
                root = parent;
            }
            if root != position {
                children.entry(root).or_default().push(position);
            }
        }
        let newest_first = |members: &mut Vec<usize>| {
            members.sort_by_key(|&row| std::cmp::Reverse(self.rows[row].session.seen_ms()));
        };
        let mut groups = BTreeMap::new();
        for (root, mut members) in children {
            newest_first(&mut members);
            members.insert(0, root);
            groups.insert(
                root,
                self.group(GroupKind::Subagents, members, range, today),
            );
        }
        for (kind, mut members) in [(GroupKind::Reviews, reviews), (GroupKind::GrokBot, bots)] {
            newest_first(&mut members);
            if let Some(&newest) = members.first() {
                groups.insert(newest, self.group(kind, members, range, today));
            }
        }
        groups
    }

    fn group(
        &self,
        kind: GroupKind,
        members: Vec<usize>,
        range: SessionRange,
        today: NaiveDate,
    ) -> SessionGroup {
        let head = &self.rows[members[0]].session;
        let mut group = SessionGroup {
            kind,
            day: None,
            tokens: 0,
            usage: Session {
                tool: head.tool,
                id: head.id.clone(),
                last_active_ms: None,
                tokens: Default::default(),
                models: BTreeMap::new(),
                projects: Default::default(),
                local_cost: Default::default(),
                native_total: None,
                recorded_calls: None,
                metadata: Default::default(),
            },
            members: Vec::new(),
        };
        for row in members.iter().map(|&row| &self.rows[row]) {
            let (day, tokens) = row.coverage(range, today).unwrap_or_default();
            let (session, _) = row.usage(range);
            let usage = &mut group.usage;
            group.day = group.day.max(day);
            group.tokens = group.tokens.saturating_add(tokens);
            usage.last_active_ms = usage.last_active_ms.max(session.seen_ms());
            // The scanner's own totals already fit, so a sum that doesn't is left as it is.
            let _ = usage.tokens.add(session.tokens);
            for (model, tokens) in &session.models {
                let _ = usage.models.entry(model.clone()).or_default().add(*tokens);
            }
            usage.local_cost.add(&session.local_cost);
            if let Some(calls) = session.recorded_calls {
                *usage.recorded_calls.get_or_insert(0) += calls;
            }
            usage.metadata.timed.add(session.metadata.timed);
        }
        group.members = members;
        group
    }

    /// Adds what each session used in the ranges ending on `day`.
    pub(crate) fn add_ranges(
        &mut self,
        day: NaiveDate,
        ranges: impl IntoIterator<Item = (SessionRange, Vec<Session>)>,
    ) {
        self.day = Some(day);
        let mut usage = BTreeMap::<_, RangeUsage>::new();
        for (range, sessions) in ranges {
            let Some(slot) = (range as usize).checked_sub(1) else {
                continue;
            };
            for session in sessions {
                let key = (session.tool, session.id.clone());
                usage.entry(key).or_default()[slot] = Some(session.into());
            }
        }
        for row in &mut self.rows {
            let key = (row.session.tool, row.session.id.clone());
            // Reasonix sessions come from their own files.
            if row.session.tool != Tool::Reasonix && !row.is_retained() {
                row.ranges = Some(usage.remove(&key).unwrap_or_default());
            }
        }
    }

    pub(crate) fn add_retained(&mut self, retained: RetainedSessions, mut titles: Sources) {
        self.retained_limited = retained.limited;
        for record in retained.rows {
            let mut samples = record.samples;
            let mut total = 0_u64;
            let complete = samples.iter_mut().all(|(_, tokens)| {
                let Some(next) = total.checked_add(*tokens) else {
                    return false;
                };
                total = next;
                *tokens = total;
                true
            });
            if !complete {
                self.retained_limited = true;
                continue;
            }
            let Some(&(day, _)) = samples.last() else {
                continue;
            };
            let key = (record.tool, record.id);
            let title = titles
                .remove(&key)
                .and_then(|source| source.title)
                .unwrap_or_else(|| format!("Retained {} session", key.0.name()));
            let haystack =
                format!("{title}\n{}\n{}\nretained usage", key.0.name(), key.1).to_lowercase();
            self.rows.push(IndexedSession {
                session: Session {
                    tool: key.0,
                    id: key.1,
                    last_active_ms: None,
                    tokens: Default::default(),
                    models: BTreeMap::new(),
                    projects: Default::default(),
                    local_cost: Default::default(),
                    native_total: Some(total),
                    recorded_calls: None,
                    metadata: Default::default(),
                },
                title,
                titled: true,
                setup: Setup::default(),
                review: false,
                activity: day.to_string(),
                transcript: None,
                day: Some(day),
                haystack,
                retained: samples,
                ranges: None,
            });
        }
    }

    pub fn search(
        &self,
        query: &str,
        tool: Option<Tool>,
        range: SessionRange,
        today: NaiveDate,
        aliases: &BTreeMap<String, String>,
    ) -> Vec<usize> {
        let query = query.to_lowercase();
        let terms: Vec<_> = query.split_whitespace().collect();
        let may_match_date = terms.iter().any(|term| {
            term.bytes()
                .all(|byte| byte.is_ascii_digit() || byte == b'-')
        });
        let aliases: BTreeMap<_, _> = aliases
            .iter()
            .filter(|_| !terms.is_empty())
            .map(|(model, alias)| (model.as_str(), alias.to_lowercase()))
            .collect();
        self.rows
            .iter()
            .enumerate()
            .filter_map(|(position, row)| {
                if tool.is_some_and(|tool| row.session.tool != tool) {
                    return None;
                }
                let (date, _) = row.coverage(range, today)?;
                let retained_date = date
                    .filter(|_| row.is_retained() && may_match_date)
                    .map(|date| date.to_string());
                terms
                    .iter()
                    .all(|term| {
                        row.haystack.contains(term)
                            || retained_date
                                .as_ref()
                                .is_some_and(|date| date.contains(term))
                            || row.session.models.keys().any(|model| {
                                aliases
                                    .get(model.as_str())
                                    .is_some_and(|alias| alias.contains(term))
                            })
                    })
                    .then_some(position)
            })
            .collect()
    }

    pub fn period(&self, range: SessionRange, today: NaiveDate) -> SessionPeriod {
        let mut report = SessionPeriod {
            total: SessionTotals::default(),
            tools: empty_tool_counts(),
            groups: self.groups(range, today),
            heads: BTreeMap::new(),
        };
        for (&head, group) in &report.groups {
            report
                .heads
                .extend(group.members.iter().map(|&member| (member, head)));
        }
        for (row, tokens) in self
            .rows
            .iter()
            .filter_map(|row| row.coverage(range, today).map(|(_, tokens)| (row, tokens)))
        {
            let (session, _) = row.usage(range);
            report.total.add(row, session, tokens);
            report.tools[row.session.tool.index()]
                .get_or_insert_with(SessionTotals::default)
                .add(row, session, tokens);
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::{SessionMetadata, Tokens};

    #[test]
    fn combines_search_terms_with_tool_and_local_activity_filters() {
        let today = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        let make = |tool, id: &str, project: &str, model: &str, date: Option<&str>| Session {
            tool,
            id: id.into(),
            last_active_ms: date.map(|value| {
                let date = value.parse::<NaiveDate>().unwrap();
                Local
                    .from_local_datetime(&date.and_hms_opt(12, 0, 0).unwrap())
                    .single()
                    .unwrap()
                    .timestamp_millis()
            }),
            tokens: Default::default(),
            models: [(model.into(), Default::default())].into(),
            projects: [project.into()].into(),
            local_cost: Default::default(),
            native_total: None,
            recorded_calls: None,
            metadata: Default::default(),
        };
        let mut unknown_time = make(Tool::Codex, "undated", "Other", "gpt-5.4", None);
        unknown_time.last_active_ms = Some(0);
        let index = SessionIndex::new(
            vec![
                make(
                    Tool::Codex,
                    "shared-id",
                    "Café",
                    "gpt-5.4",
                    Some("2027-01-02"),
                ),
                make(
                    Tool::Claude,
                    "shared-id",
                    "Café Tools",
                    "sonnet",
                    Some("2027-01-01"),
                ),
                make(
                    Tool::Codex,
                    "archived",
                    "Café",
                    "gpt-5.4",
                    Some("2026-12-31"),
                ),
                unknown_time,
            ],
            [(
                (Tool::Codex, "shared-id".into()),
                SessionSource {
                    title: Some("Renew the café labels".into()),
                    ..Default::default()
                },
            )]
            .into(),
        );
        let find = |query, tool, range| index.search(query, tool, range, today, &BTreeMap::new());
        assert_eq!(find("CAFÉ GPT", None, SessionRange::AllDates), [0, 2]);
        assert_eq!(find("RENEW Labels", None, SessionRange::AllDates), [0]);
        assert_eq!(find("shared-id", None, SessionRange::AllDates), [0, 1]);
        assert_eq!(
            find(
                " shared-id SONNET ",
                Some(Tool::Claude),
                SessionRange::Yesterday
            ),
            [1]
        );
        assert_eq!(find("2027-01", None, SessionRange::ThisMonth), [0, 1]);
        let aliases = BTreeMap::from([(
            index.rows[0].session.models.keys().next().unwrap().clone(),
            "Daily Codex".to_owned(),
        )]);
        assert_eq!(
            index.search("renew DAILY", None, SessionRange::AllDates, today, &aliases),
            [0]
        );
        assert_eq!(find("gpt", None, SessionRange::Last30Days), [0, 2]);
        assert_eq!(find("", None, SessionRange::Today), [0]);
        let period = index.period(SessionRange::Today, today);
        assert!(period.tools[Tool::Codex.index()].is_some());
        assert!(period.tools[Tool::Claude.index()].is_none());
        let period = index.period(SessionRange::AllDates, today);
        assert!(period.tools[Tool::Codex.index()].is_some());
        assert!(period.tools[Tool::Claude.index()].is_some());
        assert_eq!(find("", None, SessionRange::AllDates), [0, 1, 2, 3]);
        assert_eq!(index.rows[3].activity, "No activity date");
    }

    #[test]
    fn scanner_details_fill_gaps_and_subagents_are_found_under_their_parent() {
        let today = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        let started = Local
            .from_local_datetime(&today.and_hms_opt(9, 0, 0).unwrap())
            .single()
            .unwrap()
            .timestamp_millis();
        let make = |id: &str, title: Option<&str>, parent: Option<&str>| Session {
            tool: Tool::Codex,
            id: id.into(),
            last_active_ms: None,
            tokens: Default::default(),
            models: BTreeMap::new(),
            projects: Default::default(),
            local_cost: Default::default(),
            native_total: None,
            recorded_calls: None,
            metadata: SessionMetadata {
                title: title.map(str::to_owned),
                started_ms: Some(started),
                parent: parent.map(str::to_owned),
                ..Default::default()
            },
        };
        let source = SessionSource {
            title: Some("Native title".into()),
            ..Default::default()
        };
        let index = SessionIndex::new(
            vec![
                make("root", Some("Scanner title"), None),
                make("child", Some("Explore parser"), Some("root")),
                make("grandchild", Some("Check fixtures"), Some("child")),
                make("orphan", None, Some("missing")),
                make("loop-a", Some("First loop"), Some("loop-b")),
                make("loop-b", Some("Second loop"), Some("loop-a")),
            ],
            [((Tool::Codex, "root".into()), source)].into(),
        );
        assert_eq!(index.rows[0].title, "Native title");
        assert_eq!(index.rows[1].title, "Explore parser");
        assert_eq!(index.rows[3].title, "Codex · orphan");
        let find = |query| index.search(query, None, SessionRange::Today, today, &BTreeMap::new());
        assert_eq!(find("PARSER explore"), [0, 1]);
        assert_eq!(find("fixtures NATIVE"), [0]);
        assert_eq!(find("fixtures"), [0, 1, 2]);
        assert_eq!(find("first loop"), [4, 5]);
        assert_eq!(find("orphan"), [3]);
    }

    #[test]
    fn subagents_reviews_and_bots_share_one_row_each_within_the_range() {
        let today = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        let at = |day: NaiveDate, hour| {
            Local
                .from_local_datetime(&day.and_hms_opt(hour, 0, 0).unwrap())
                .single()
                .unwrap()
                .timestamp_millis()
        };
        let yesterday = today.pred_opt().unwrap();
        let make = |tool, id: &str, parent: Option<&str>, stamp, input| Session {
            tool,
            id: id.into(),
            last_active_ms: Some(stamp),
            tokens: Tokens {
                input,
                ..Default::default()
            },
            models: [(
                format!("model-{input}"),
                Tokens {
                    input,
                    ..Default::default()
                },
            )]
            .into(),
            projects: Default::default(),
            local_cost: Default::default(),
            native_total: None,
            recorded_calls: Some(1),
            metadata: SessionMetadata {
                parent: parent.map(str::to_owned),
                ..Default::default()
            },
        };
        let review = |id: &str| {
            let source = SessionSource {
                review: true,
                ..Default::default()
            };
            ((Tool::Codex, id.to_owned()), source)
        };
        let index = SessionIndex::new(
            vec![
                make(Tool::Codex, "root", None, at(today, 8), 10),
                make(Tool::Codex, "child", Some("root"), at(today, 9), 20),
                make(Tool::Codex, "grandchild", Some("child"), at(today, 10), 40),
                make(Tool::Codex, "orphan", Some("missing"), at(today, 7), 80),
                make(Tool::Codex, "loop-a", Some("loop-b"), at(today, 7), 1),
                make(Tool::Codex, "loop-b", Some("loop-a"), at(today, 7), 2),
                make(Tool::Codex, "review-1", Some("root"), at(yesterday, 9), 3),
                make(Tool::Codex, "review-2", Some("root"), at(today, 6), 5),
                make(Tool::Claude, "child", Some("root"), at(today, 6), 7),
            ],
            [review("review-1"), review("review-2")].into(),
        );
        let period = index.period(SessionRange::AllDates, today);
        assert_eq!(period.groups.keys().copied().collect::<Vec<_>>(), [0, 7]);
        let family = &period.groups[&0];
        assert_eq!(family.kind, GroupKind::Subagents);
        assert_eq!(family.members, [0, 2, 1]);
        assert_eq!((family.tokens, family.usage.total()), (70, 70));
        assert_eq!(family.usage.models.len(), 3);
        assert_eq!(family.usage.recorded_calls, Some(3));
        assert_eq!(family.usage.last_active_ms, Some(at(today, 10)));
        let reviews = &period.groups[&7];
        assert_eq!(reviews.kind, GroupKind::Reviews);
        assert_eq!(reviews.members, [7, 6]);
        // A search that finds only a member shows the row that holds it.
        assert_eq!(period.list_rows(vec![2, 3, 6]), [0, 3, 7]);

        // Members outside the range are neither counted nor listed.
        let day = index.period(SessionRange::Yesterday, today);
        assert_eq!(day.groups.keys().copied().collect::<Vec<_>>(), [6]);
        assert_eq!(day.groups[&6].tokens, 3);
        let grouped: u64 = period.groups.values().map(|group| group.tokens).sum();
        assert_eq!(period.total.tokens, u128::from(grouped + 80 + 1 + 2 + 7));
    }
}
