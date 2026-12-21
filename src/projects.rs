use crate::session_history::SessionRange;
use crate::usage::{ByTool, SessionCost, Tokens, Tool};
use chrono::NaiveDate;
use serde::Serialize;
use std::collections::BTreeMap;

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
    sessions: BTreeMap<(Tool, String), u64>,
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
            sessions: BTreeMap::new(),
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
            *self.sessions.entry((tool, session)).or_default() += tokens.total();
        }
        Ok(())
    }

    pub fn session_keys(&self) -> impl Iterator<Item = (Tool, &str)> {
        self.sessions.keys().map(|(tool, id)| (*tool, id.as_str()))
    }

    pub(crate) fn session_amounts(&self) -> impl Iterator<Item = (Tool, &str, u64)> {
        self.sessions
            .iter()
            .map(|((tool, id), &tokens)| (*tool, id.as_str(), tokens))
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

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectHeadline {
    pub tokens: u128,
    pub cost_usd: Option<f64>,
    pub unpriced_tokens: u128,
}

pub struct ProjectReport {
    pub day: NaiveDate,
    pub range: ProjectRange,
    pub rows: Vec<Project>,
    pub totals: ByTool<u128>,
    pub(crate) headline: ProjectHeadline,
}

impl ProjectReport {
    pub(crate) fn new(
        day: NaiveDate,
        range: ProjectRange,
        rows: Vec<Project>,
        totals: ByTool<u128>,
    ) -> Self {
        let (cost_usd, unpriced_tokens) =
            rows.iter().fold((0.0, 0), |(cost, unpriced), project| {
                (
                    cost + project.cost.usd,
                    unpriced + u128::from(project.cost.unpriced),
                )
            });
        let headline = ProjectHeadline {
            tokens: totals.iter().sum(),
            cost_usd: cost_usd.is_finite().then_some(cost_usd),
            unpriced_tokens,
        };
        Self {
            day,
            range,
            rows,
            totals,
            headline,
        }
    }
}
