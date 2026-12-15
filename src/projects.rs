use crate::session_history::SessionRange;
use crate::usage::{ByTool, SessionCost, Tokens, Tool};
use chrono::NaiveDate;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProjectRange {
    Today,
    Yesterday,
    Week,
    Last7,
    #[default]
    Month,
    Last30,
    AllTime,
}

impl ProjectRange {
    pub const ALL: [Self; 5] = [
        Self::Today,
        Self::Last7,
        Self::Month,
        Self::Last30,
        Self::AllTime,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Yesterday => "Yesterday",
            Self::Week => "This week",
            Self::Last7 => "Last 7 days",
            Self::Month => "This month",
            Self::Last30 => "Last 30 days",
            Self::AllTime => "All time",
        }
    }

    pub(crate) fn bounds(self, today: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
        let range = match self {
            Self::Today => SessionRange::Today,
            Self::Yesterday => SessionRange::Yesterday,
            Self::Week => SessionRange::ThisWeek,
            Self::Last7 => SessionRange::Last7Days,
            Self::Month => SessionRange::ThisMonth,
            Self::Last30 => SessionRange::Last30Days,
            Self::AllTime => SessionRange::AllDates,
        };
        range.bounds(today)
    }
}

pub struct Project {
    pub key: Option<String>,
    pub name: String,
    pub tokens: Tokens,
    pub tools: BTreeMap<Tool, Tokens>,
    pub models: BTreeMap<Tool, BTreeMap<String, Tokens>>,
    pub cost: SessionCost,
    sessions: BTreeSet<(Tool, String)>,
}

impl Project {
    pub fn new(key: Option<String>, name: String) -> Self {
        Self {
            key,
            name,
            tokens: Tokens::default(),
            tools: BTreeMap::new(),
            models: BTreeMap::new(),
            cost: SessionCost::default(),
            sessions: BTreeSet::new(),
        }
    }

    pub fn add(
        &mut self,
        tool: Tool,
        model: String,
        session: Option<String>,
        tokens: Tokens,
    ) -> Result<(), &'static str> {
        self.tokens.add(tokens)?;
        self.tools.entry(tool).or_default().add(tokens)?;
        self.models
            .entry(tool)
            .or_default()
            .entry(model)
            .or_default()
            .add(tokens)?;
        if let Some(session) = session.filter(|id| !id.is_empty()) {
            self.sessions.insert((tool, session));
        }
        Ok(())
    }

    pub fn session_keys(&self) -> impl Iterator<Item = (Tool, &str)> {
        self.sessions.iter().map(|(tool, id)| (*tool, id.as_str()))
    }

    pub fn session_count(&self) -> usize {
        self.sessions.len()
    }

    pub fn matches(&self, query: &str) -> bool {
        if query.trim().is_empty() {
            return true;
        }
        let name = self.name.to_lowercase();
        let identity = self
            .key
            .as_deref()
            .map(str::to_lowercase)
            .unwrap_or_default();
        query
            .split_whitespace()
            .all(|term| name.contains(term) || identity.contains(term))
    }
}

pub struct ProjectReport {
    pub day: NaiveDate,
    pub range: ProjectRange,
    pub rows: Vec<Project>,
    pub totals: ByTool<u128>,
}
