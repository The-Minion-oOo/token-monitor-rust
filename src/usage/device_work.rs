//! The sessions and projects of other devices as the lists of the Dashboard and the recap show
//! them, with or without the ones of this computer.

use super::dashboard_work::{Entry, Row, WorkReport};
use super::{Session, SessionCost, SessionMetadata, Tokens, Tool, empty_tool_counts};
use crate::hub::projects::Project as SharedProject;
use crate::hub_client::work::DeviceWork;
use crate::projects::{Project, ProjectRange, ProjectReport};
use chrono::{DateTime, NaiveDate};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;

/// The start of an ID that is only a long hash. The rest says nothing to a person.
const SHORT_ID: usize = 12;

pub(crate) struct DevicesWork {
    pub report: Arc<WorkReport>,
    /// Whether some usage of the devices is not among the sessions or the projects.
    pub partial: bool,
}

impl DevicesWork {
    /// Without `local`, this computer is not one of the devices.
    pub(crate) fn new(
        local: Option<&WorkReport>,
        devices: &[Arc<DeviceWork>],
        range: ProjectRange,
        day: NaiveDate,
    ) -> Self {
        // A device sends its sessions of this month at most.
        let mut partial = range == ProjectRange::AllTime && !devices.is_empty();
        let mut sessions = Vec::new();
        let mut shared = Projects::default();
        for work in devices {
            partial |= work.incomplete || work.projects.incomplete;
            for row in work.sessions.values() {
                match read_session(&work.device, row) {
                    Some(session) => sessions.push(session),
                    None => partial = true,
                }
            }
            for project in work.projects.rows.values() {
                partial |= !shared.add(&work.device, project);
            }
        }
        for session in &sessions {
            shared.count(session);
        }
        let mut totals = local.map_or_else(empty_tool_counts, |local| local.projects.totals);
        for session in &sessions {
            totals[session.tool.index()] += u128::from(session.total());
        }
        let unassigned = local.map_or_else(Vec::new, |local| shared.add_local(&local.projects));
        let mut rows: Vec<_> = shared.0.into_values().chain(unassigned).collect();
        rows.sort_by_key(|project| std::cmp::Reverse(project.tokens.total()));
        let projects = ProjectReport::new(day, range, rows, totals);
        let mut report = WorkReport::new(projects, sessions, Default::default(), false);
        if let Some(local) = local {
            report.add(local);
        }
        Self {
            report: Arc::new(report),
            partial,
        }
    }
}

impl WorkReport {
    /// Adds the sessions of another report.
    fn add(&mut self, other: &Self) {
        let first = self.sessions.len();
        self.sessions.extend(other.sessions.iter().map(|row| Row {
            session: row.session.clone(),
            title: row.title.clone(),
        }));
        self.setups.extend(other.setups.iter().cloned());
        self.entries.extend(other.entries.iter().map(|entry| Entry {
            members: entry.members.iter().map(|row| first + row).collect(),
            ..entry.clone()
        }));
        for (total, count) in self.conversations.iter_mut().zip(other.conversations) {
            *total += count;
        }
        self.more_titles |= other.more_titles;
    }
}

/// By name. Two devices don't have the same folders.
#[derive(Default)]
struct Projects(BTreeMap<String, Project>);

impl Projects {
    fn entry(&mut self, label: &str) -> Option<&mut Project> {
        let key = SharedProject::of(label)?.key();
        let row = self.0.entry(key.clone());
        let row = row.or_insert_with(|| Project::new(Some(key), label.to_owned()));
        // Every device shows the same one of two spellings.
        if label.encode_utf16().lt(row.name.encode_utf16()) {
            label.clone_into(&mut row.name);
        }
        Some(row)
    }

    /// Returns `false` when some of it could not be read.
    fn add(&mut self, device: &str, source: &SharedProject) -> bool {
        let Some(row) = self.entry(&source.label) else {
            return false;
        };
        let tools: BTreeMap<_, _> = (source.clients.iter())
            .filter_map(|(client, tokens)| Some((read_tool(client)?, *tokens)))
            .collect();
        // The device doesn't say which tool used a model. The names are shown without it.
        let main = tools.iter().max_by_key(|(_, tokens)| **tokens);
        let models = main.into_iter().flat_map(|(tool, _)| {
            let models = source.models.iter();
            models.map(|(model, tokens)| (*tool, model.clone(), *tokens))
        });
        let cost = SessionCost {
            usd: source.cost_usd,
            unpriced: source.unpriced_tokens,
        };
        row.add_shared(device, source.tokens, &tools, models, &cost)
            .is_ok()
    }

    /// Lets the project of a session know about it.
    fn count(&mut self, session: &Session) {
        let label = session.projects.first();
        let project = label.and_then(|label| SharedProject::of(label));
        if let Some(row) = project.and_then(|project| self.0.get_mut(&project.key())) {
            row.add_session(session.tool, session.id.clone(), session.total());
        }
    }

    /// Returns the usage without a folder.
    fn add_local(&mut self, local: &ProjectReport) -> Vec<Project> {
        let mut unassigned = Vec::new();
        for project in &local.rows {
            let row = project.key.as_ref().and_then(|_| self.entry(&project.name));
            if row.is_none_or(|row| row.absorb(project).is_err()) {
                unassigned.push(project.clone());
            }
        }
        unassigned
    }
}

fn read_tool(client: &str) -> Option<Tool> {
    let client = client.trim();
    Tool::ALL
        .into_iter()
        .find(|tool| tool.id().eq_ignore_ascii_case(client))
}

/// A session of a device. Its ID starts with the device, because two can have the same.
fn read_session(device: &str, row: &Value) -> Option<Session> {
    let tool = read_tool(row["client"].as_str()?)?;
    let id = |value: &Value| {
        let id = value.as_str().filter(|id| !id.is_empty())?;
        let hash = id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit());
        let id = if hash { &id[..SHORT_ID] } else { id };
        Some(format!("{device}/{id}"))
    };
    let time = |value: &Value| {
        let time = DateTime::parse_from_rfc3339(value.as_str()?).ok()?;
        Some(time.timestamp_millis()).filter(|&ms| ms > 0)
    };
    let tokens = row["totalTokens"].as_u64()?;
    let usd = row["costUsd"].as_f64();
    let usd = usd.filter(|usd| usd.is_finite() && *usd >= 0.0);
    let unpriced = usd.map_or(tokens, |_| {
        row["unpricedTokens"].as_u64().unwrap_or(0).min(tokens)
    });
    let same_tool = row["parentClient"]
        .as_str()
        .is_none_or(|client| read_tool(client) == Some(tool));
    let models = row["models"].as_object().into_iter().flatten();
    let project = row["projectLabel"].as_str().and_then(SharedProject::of);
    Some(Session {
        tool,
        id: id(&row["sessionId"])?,
        last_active_ms: time(&row["lastUsedAt"]),
        // The device doesn't have to tell the kinds of tokens.
        tokens: Tokens::default(),
        models: models
            .filter_map(|(model, tokens)| {
                let input = tokens.as_u64()?;
                let tokens = Tokens {
                    input,
                    ..Tokens::default()
                };
                Some((model.clone(), tokens))
            })
            .collect(),
        projects: project.into_iter().map(|project| project.label).collect(),
        local_cost: SessionCost {
            usd: usd.unwrap_or(0.0),
            unpriced,
        },
        native_total: Some(tokens),
        recorded_calls: None,
        metadata: SessionMetadata {
            title: None,
            started_ms: time(&row["startedAt"]),
            parent: id(&row["parentSessionId"]).filter(|_| same_tool),
            ..SessionMetadata::default()
        },
    })
}
