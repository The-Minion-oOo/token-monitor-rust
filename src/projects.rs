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

impl From<SessionRange> for ProjectRange {
    fn from(range: SessionRange) -> Self {
        match range {
            SessionRange::Today => Self::Today,
            SessionRange::Yesterday => Self::Yesterday,
            SessionRange::ThisWeek => Self::Week,
            SessionRange::Last7Days => Self::Last7,
            SessionRange::ThisMonth => Self::Month,
            SessionRange::Last30Days => Self::Last30,
            SessionRange::AllDates => Self::AllTime,
        }
    }
}

impl ProjectRange {
    pub(crate) fn bounds(self, today: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
        self.sessions().bounds(today)
    }

    pub(crate) fn only_tracked(self) -> bool {
        self.sessions().only_tracked()
    }

    fn sessions(self) -> SessionRange {
        match self {
            Self::Today => SessionRange::Today,
            Self::Yesterday => SessionRange::Yesterday,
            Self::Week => SessionRange::ThisWeek,
            Self::Last7 => SessionRange::Last7Days,
            Self::Month => SessionRange::ThisMonth,
            Self::Last30 => SessionRange::Last30Days,
            Self::AllTime => SessionRange::AllDates,
        }
    }
}

#[derive(Clone)]
pub struct Project {
    pub key: Option<String>,
    pub name: String,
    pub tokens: Tokens,
    pub tools: BTreeMap<Tool, Tokens>,
    pub models: BTreeMap<Tool, BTreeMap<String, Tokens>>,
    pub cost: SessionCost,
    /// The part of `tokens` from devices that don't tell the kinds. It counts as input there.
    pub unsorted: u64,
    /// The part that each other device used, by its ID.
    pub devices: BTreeMap<String, u64>,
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
            unsorted: 0,
            devices: BTreeMap::new(),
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

    /// Adds what another device used in a project with this name.
    pub(crate) fn add_shared(
        &mut self,
        device: &str,
        tokens: u64,
        tools: &BTreeMap<Tool, u64>,
        models: impl Iterator<Item = (Tool, String, u64)>,
        cost: &SessionCost,
    ) -> Result<(), &'static str> {
        let count = |input| Tokens {
            input,
            ..Tokens::default()
        };
        self.tokens.add(count(tokens))?;
        self.unsorted += tokens;
        *self.devices.entry(device.to_owned()).or_default() += tokens;
        self.cost.add(cost);
        for (&tool, &tokens) in tools {
            self.tools.entry(tool).or_default().add(count(tokens))?;
        }
        for (tool, model, tokens) in models {
            let models = self.models.entry(tool).or_default();
            models.entry(model).or_default().add(count(tokens))?;
        }
        Ok(())
    }

    pub(crate) fn add_session(&mut self, tool: Tool, id: String, tokens: u64) {
        *self.sessions.entry((tool, id)).or_default() += tokens;
    }

    /// Adds the usage of a project with the same name.
    pub(crate) fn absorb(&mut self, other: &Self) -> Result<(), &'static str> {
        self.tokens.add(other.tokens)?;
        self.unsorted += other.unsorted;
        self.cost.add(&other.cost);
        for (&tool, &tokens) in &other.tools {
            self.tools.entry(tool).or_default().add(tokens)?;
        }
        for (&tool, models) in &other.models {
            let own = self.models.entry(tool).or_default();
            for (model, &tokens) in models {
                own.entry(model.clone()).or_default().add(tokens)?;
            }
        }
        for (key, tokens) in &other.sessions {
            *self.sessions.entry(key.clone()).or_default() += tokens;
        }
        Ok(())
    }

    /// The tokens by kind, without those of an unknown kind.
    pub(crate) fn sorted_tokens(&self) -> Tokens {
        Tokens {
            input: self.tokens.input.saturating_sub(self.unsorted),
            ..self.tokens
        }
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
