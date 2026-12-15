use crate::transcripts::{SessionSource, Sources, Transcript};
use crate::usage::{ByTool, Session, Tool, empty_tool_counts, month_start};
use chrono::{Datelike, Days, Local, NaiveDate, TimeZone};
use std::collections::BTreeMap;
use std::fmt::Write;

#[derive(Clone, Copy, Default, Eq, PartialEq)]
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
    pub fn label(self) -> &'static str {
        match self {
            Self::AllDates => "All dates",
            Self::Today => "Today",
            Self::Yesterday => "Yesterday",
            Self::ThisWeek => "This week",
            Self::Last7Days => "Last 7 days",
            Self::ThisMonth => "This month",
            Self::Last30Days => "Last 30 days",
        }
    }

    fn includes(self, today: NaiveDate, date: Option<NaiveDate>) -> bool {
        let Some(date) = date else {
            return self == Self::AllDates;
        };
        match self {
            Self::AllDates => true,
            Self::Today => date == today,
            Self::Yesterday => Some(date) == today.pred_opt(),
            Self::ThisWeek => (today
                .checked_sub_days(Days::new(u64::from(today.weekday().num_days_from_sunday())))
                .unwrap_or(NaiveDate::MIN)..=today)
                .contains(&date),
            Self::Last7Days => (today
                .checked_sub_days(Days::new(6))
                .unwrap_or(NaiveDate::MIN)..=today)
                .contains(&date),
            Self::ThisMonth => (month_start(today)..=today).contains(&date),
            Self::Last30Days => (today
                .checked_sub_days(Days::new(29))
                .unwrap_or(NaiveDate::MIN)..=today)
                .contains(&date),
        }
    }
}

pub struct IndexedSession {
    pub session: Session,
    pub title: String,
    pub activity: String,
    pub transcript: Option<Transcript>,
    day: Option<NaiveDate>,
    haystack: String,
}

impl IndexedSession {
    fn new(session: Session, source: SessionSource) -> Self {
        let timestamp = session
            .last_active_ms
            .filter(|&ms| ms > 0)
            .and_then(|ms| Local.timestamp_millis_opt(ms).single());
        let day = timestamp.as_ref().map(|time| time.date_naive());
        let activity = timestamp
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
        let title = source.title.unwrap_or_else(|| {
            session.projects.first().map_or_else(
                || {
                    let id = session.id.rsplit(['/', '\\']).next().unwrap_or(&session.id);
                    format!("{provider} · {id}")
                },
                |project| format!("{provider} · {project}"),
            )
        });
        let _ = writeln!(metadata, "{title}");
        Self {
            session,
            title,
            activity,
            transcript: source.transcript,
            day,
            haystack: metadata.to_lowercase(),
        }
    }
}

pub struct SessionIndex {
    pub rows: Vec<IndexedSession>,
    pub more_titles: bool,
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
    fn add(&mut self, session: &Session) {
        if !session.usage_available() {
            self.has_missing_usage = true;
            return;
        }
        self.has_known_usage = true;
        self.tokens += u128::from(session.total());
        self.cost_usd += session.local_cost.usd;
        self.unpriced += u128::from(session.local_cost.unpriced);
    }
}

pub struct SessionPeriod {
    pub total: SessionTotals,
    pub tools: ByTool<Option<SessionTotals>>,
}

impl SessionIndex {
    pub fn new(sessions: Vec<Session>, mut sources: Sources) -> Self {
        Self {
            more_titles: false,
            rows: sessions
                .into_iter()
                .map(|session| {
                    let source = sources
                        .remove(&(session.tool, session.id.clone()))
                        .unwrap_or_default();
                    IndexedSession::new(session, source)
                })
                .collect(),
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
        let aliases: BTreeMap<_, _> = aliases
            .iter()
            .filter(|_| !terms.is_empty())
            .map(|(model, alias)| (model.as_str(), alias.to_lowercase()))
            .collect();
        self.rows
            .iter()
            .enumerate()
            .filter_map(|(position, row)| {
                (tool.is_none_or(|tool| row.session.tool == tool)
                    && range.includes(today, row.day)
                    && terms.iter().all(|term| {
                        row.haystack.contains(term)
                            || row.session.models.keys().any(|model| {
                                aliases
                                    .get(model.as_str())
                                    .is_some_and(|alias| alias.contains(term))
                            })
                    }))
                .then_some(position)
            })
            .collect()
    }

    pub fn period(&self, range: SessionRange, today: NaiveDate) -> SessionPeriod {
        let mut report = SessionPeriod {
            total: SessionTotals::default(),
            tools: empty_tool_counts(),
        };
        for row in self
            .rows
            .iter()
            .filter(|row| range.includes(today, row.day))
        {
            report.total.add(&row.session);
            report.tools[row.session.tool.index()]
                .get_or_insert_with(SessionTotals::default)
                .add(&row.session);
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                    transcript: None,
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
}
