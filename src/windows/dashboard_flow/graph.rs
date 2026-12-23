use crate::projects::Project;
use crate::session_activity::State;
use crate::usage::{Tool, WorkSessionRow};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use super::super::dashboard_attribution::{self, Key as AttributionKey};

const HUB_CAP: usize = 32;
const END_CAP: usize = 40;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::windows) enum Key {
    Device,
    Workspace(Option<String>),
    Session(Tool, String),
    Tool(Tool),
    Model(String),
    Unclassified,
}

impl Key {
    pub(super) fn display_id(&self) -> (&str, &str, &str) {
        match self {
            Self::Device => ("device", "", ""),
            Self::Workspace(Some(key)) => ("workspace", "recorded", key),
            Self::Workspace(None) => ("workspace", "unassigned", ""),
            Self::Session(tool, key) => ("session", tool.id(), key),
            Self::Tool(tool) => ("tool", tool.id(), ""),
            Self::Model(key) => ("model", key, ""),
            Self::Unclassified => ("unclassified", "", ""),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Usage {
    pub(super) tokens: Option<u128>,
    pub(super) cost: Option<f64>,
    pub(super) unpriced: u128,
}

impl Usage {
    fn from_attribution(row: &dashboard_attribution::Row) -> Self {
        Self {
            tokens: Some(row.usage.tokens),
            cost: row.usage.cost,
            unpriced: row.usage.unpriced,
        }
    }

    fn from_session(tokens: u64, cost: &crate::usage::SessionCost) -> Self {
        Self {
            tokens: Some(tokens.into()),
            cost: Some(cost.usd),
            unpriced: cost.unpriced.into(),
        }
    }

    pub(super) fn priced(self) -> Option<f64> {
        self.cost
            .filter(|&value| value != 0.0 || self.unpriced == 0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Details {
    Device,
    Workspace(Vec<Tool>),
    Session { state: State, model: Option<String> },
    Attribution,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Node {
    pub(super) key: Key,
    pub(super) label: String,
    pub(super) usage: Usage,
    pub(super) accent: Option<Tool>,
    pub(super) active_count: usize,
    pub(super) sources: Vec<(String, u128)>,
    pub(super) details: Details,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub(super) struct Edge {
    pub(super) from: usize,
    pub(super) to: usize,
    pub(super) tokens: u128,
    pub(super) active: bool,
    #[serde(skip)]
    pub(super) tool: Option<Tool>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Kind {
    Sessions,
    Tools,
}

#[derive(Debug)]
pub(super) struct Graph {
    pub(super) kind: Kind,
    pub(super) device: Node,
    pub(super) hubs: Vec<Node>,
    pub(super) endpoints: Vec<Node>,
    pub(super) first: Vec<Edge>,
    pub(super) second: Vec<Edge>,
    pub(super) active_workspaces: BTreeSet<Option<String>>,
    pub(super) device_workspace: Option<String>,
}

impl Graph {
    fn empty(kind: Kind, label: &str, usage: Usage, active_count: usize) -> Self {
        Self {
            kind,
            device: Node {
                key: Key::Device,
                label: label.to_owned(),
                usage,
                accent: None,
                active_count,
                sources: Vec::new(),
                details: Details::Device,
            },
            hubs: Vec::new(),
            endpoints: Vec::new(),
            first: Vec::new(),
            second: Vec::new(),
            active_workspaces: BTreeSet::new(),
            device_workspace: None,
        }
    }

    pub(super) fn sessions(
        label: &str,
        usage: Usage,
        projects: &[Project],
        ranked: &[(&WorkSessionRow, State)],
    ) -> Self {
        let active: BTreeSet<_> = ranked
            .iter()
            .filter(|(_, state)| *state != State::Idle)
            .map(|(row, _)| (row.session.tool, row.session.id.as_str()))
            .collect();
        let mut graph = Self::empty(Kind::Sessions, label, usage, active.len());
        let mut active_locations = BTreeMap::new();
        let latest = ranked
            .iter()
            .filter(|(row, _)| row.session.last_active_ms.is_some())
            .max_by_key(|(row, state)| (*state != State::Idle, row.session.last_active_ms))
            .map(|(row, _)| (row.session.tool, row.session.id.as_str()));
        let mut latest_location = None;
        for (index, project) in projects.iter().enumerate() {
            for (tool, session, _) in project.session_amounts() {
                if latest == Some((tool, session)) {
                    latest_location = Some(if latest_location.is_none() {
                        Some(index)
                    } else {
                        None
                    });
                }
                if active.contains(&(tool, session)) {
                    // A range can record several workspaces without a timestamp for each allocation.
                    active_locations
                        .entry((tool, session))
                        .and_modify(|workspace| *workspace = None)
                        .or_insert(Some(index));
                }
            }
        }
        graph.device_workspace = latest_location
            .flatten()
            .map(|index| &projects[index])
            .filter(|project| project.key.is_some())
            .map(|project| project.name.clone());

        let mut workspaces: Vec<_> = projects
            .iter()
            .enumerate()
            .map(|(index, project)| {
                let active_count = project
                    .session_amounts()
                    .filter(|(tool, id, _)| {
                        active_locations.get(&(*tool, *id)) == Some(&Some(index))
                    })
                    .count();
                if active_count > 0 {
                    graph.active_workspaces.insert(project.key.clone());
                }
                (
                    Reverse(active_count),
                    Reverse(project.tokens.total()),
                    project,
                    index,
                )
            })
            .collect();
        workspaces.sort_unstable_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.key.cmp(&b.2.key))
        });
        let mut links: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for (index, (Reverse(active_count), Reverse(tokens), project, project_index)) in
            workspaces.into_iter().take(HUB_CAP).enumerate()
        {
            let active_tool = project
                .session_amounts()
                .filter(|(tool, id, _)| {
                    active_locations.get(&(*tool, *id)) == Some(&Some(project_index))
                })
                .map(|(tool, _, _)| tool)
                .next();
            let accent = active_tool.or_else(|| {
                project
                    .tools
                    .iter()
                    .max_by_key(|(_, tokens)| tokens.total())
                    .map(|(&tool, _)| tool)
            });
            let mut tools: Vec<_> = project.tools.iter().collect();
            tools.sort_unstable_by_key(|(tool, tokens)| (Reverse(tokens.total()), **tool));
            graph.hubs.push(Node {
                key: Key::Workspace(project.key.clone()),
                label: project.name.clone(),
                usage: Usage::from_session(tokens, &project.cost),
                accent,
                active_count,
                sources: largest(
                    project
                        .tools
                        .iter()
                        .map(|(&tool, count)| (tool.name().to_owned(), count.total().into())),
                ),
                details: Details::Workspace(
                    tools.into_iter().take(3).map(|(&tool, _)| tool).collect(),
                ),
            });
            graph.first.push(Edge {
                from: 0,
                to: index,
                tokens: tokens.into(),
                active: active_count > 0,
                tool: accent,
            });
            for (tool, id, tokens) in project.session_amounts() {
                let active = active_locations.get(&(tool, id)) == Some(&Some(project_index));
                links
                    .entry((tool, id))
                    .or_default()
                    .push((index, tokens, active));
            }
        }
        for (row, state) in ranked {
            let session = &row.session;
            let Some(memberships) = links.get(&(session.tool, session.id.as_str())) else {
                continue;
            };
            if graph.endpoints.len() == END_CAP {
                break;
            }
            let target = graph.endpoints.len();
            let active = *state != State::Idle;
            graph.endpoints.push(Node {
                key: Key::Session(session.tool, session.id.clone()),
                label: row.title.clone(),
                usage: Usage::from_session(session.total(), &session.local_cost),
                accent: Some(session.tool),
                active_count: usize::from(active),
                sources: largest(
                    memberships
                        .iter()
                        .map(|&(hub, tokens, _)| (graph.hubs[hub].label.clone(), tokens.into())),
                ),
                details: Details::Session {
                    state: *state,
                    model: session
                        .models
                        .keys()
                        .next()
                        .filter(|_| session.models.len() == 1)
                        .cloned(),
                },
            });
            for &(hub, tokens, active) in memberships {
                graph.second.push(Edge {
                    from: hub,
                    to: target,
                    tokens: tokens.into(),
                    active,
                    tool: Some(session.tool),
                });
            }
        }
        graph
    }

    pub(super) fn tools(
        label: &str,
        unknown_model: &str,
        usage: Usage,
        attribution: &dashboard_attribution::Frame,
        live_rate: bool,
    ) -> Self {
        let mut graph = Self::empty(Kind::Tools, label, usage, 0);
        let mut tools: Vec<_> = attribution
            .tools
            .iter()
            .filter(|row| row.usage.tokens > 0)
            .collect();
        tools.sort_by_key(|row| (Reverse(row.usage.tokens), row.tool));
        let mut positions = BTreeMap::new();
        for row in tools.into_iter().take(HUB_CAP) {
            let index = graph.hubs.len();
            let models = attribution.links.get(&row.tool);
            positions.insert(row.tool, index);
            graph.hubs.push(Node {
                key: Key::Tool(row.tool),
                label: row.label.clone(),
                usage: Usage::from_attribution(row),
                accent: Some(row.tool),
                active_count: usize::from(live_rate),
                sources: largest(
                    models
                        .into_iter()
                        .flatten()
                        .map(|value| (value.label.clone(), value.usage.tokens)),
                ),
                details: Details::Attribution,
            });
            graph.first.push(Edge {
                from: 0,
                to: index,
                tokens: row.usage.tokens,
                active: live_rate,
                tool: Some(row.tool),
            });
        }
        let mut models: Vec<_> = attribution
            .models
            .iter()
            .filter(|row| row.usage.tokens > 0)
            .collect();
        models.sort_by_key(|row| (Reverse(row.usage.tokens), row.label.as_str()));
        for row in models.into_iter().take(END_CAP) {
            let AttributionKey::Model(key) = &row.key else {
                continue;
            };
            let target = graph.endpoints.len();
            let sources = attribution
                .links
                .iter()
                .filter_map(|(&tool, rows)| {
                    let value = rows.iter().find(|candidate| candidate.key == row.key)?;
                    if let Some(&hub) = positions.get(&tool) {
                        graph.second.push(Edge {
                            from: hub,
                            to: target,
                            tokens: value.usage.tokens,
                            active: false,
                            tool: Some(tool),
                        });
                    }
                    Some((tool.name().to_owned(), value.usage.tokens))
                })
                .collect::<Vec<_>>();
            graph.endpoints.push(Node {
                key: Key::Model(key.clone()),
                label: row.label.clone(),
                usage: Usage::from_attribution(row),
                accent: Some(row.tool),
                active_count: 0,
                sources: largest(sources),
                details: Details::Attribution,
            });
        }
        if graph.endpoints.len() < END_CAP {
            let target = graph.endpoints.len();
            let mut unknown = Vec::new();
            for (tool, &hub) in &positions {
                let known: u128 = attribution
                    .links
                    .get(tool)
                    .into_iter()
                    .flatten()
                    .filter_map(|row| Usage::from_attribution(row).tokens)
                    .sum();
                let unmatched = graph.hubs[hub]
                    .usage
                    .tokens
                    .unwrap_or_default()
                    .saturating_sub(known);
                if unmatched > 0 {
                    unknown.push((tool.name().to_owned(), unmatched));
                    graph.second.push(Edge {
                        from: hub,
                        to: target,
                        tokens: unmatched,
                        active: false,
                        tool: Some(*tool),
                    });
                }
            }
            if !unknown.is_empty() {
                graph.endpoints.push(Node {
                    key: Key::Unclassified,
                    label: unknown_model.to_owned(),
                    usage: Usage {
                        tokens: Some(unknown.iter().map(|(_, amount)| amount).sum()),
                        ..Usage::default()
                    },
                    accent: None,
                    active_count: 0,
                    sources: largest(unknown),
                    details: Details::Attribution,
                });
            }
        }
        graph
    }
}

fn largest(values: impl IntoIterator<Item = (String, u128)>) -> Vec<(String, u128)> {
    let mut rows: Vec<_> = values
        .into_iter()
        .filter(|(_, amount)| *amount > 0)
        .collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    rows.truncate(3);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::{Session, SessionCost, Tokens};

    #[test]
    fn one_session_split_between_workspaces_keeps_exact_route_amounts() {
        let part = |input| Tokens {
            input,
            ..Tokens::default()
        };
        let mut first = Project::new(Some("first".to_owned()), "Work".to_owned());
        let mut second = Project::new(Some("second".to_owned()), "Work".to_owned());
        for (project, amount) in [(&mut first, 30), (&mut second, 70)] {
            project
                .add(
                    Tool::Codex,
                    "gpt-test".to_owned(),
                    Some("session".to_owned()),
                    part(amount),
                )
                .unwrap();
        }
        let row = WorkSessionRow {
            title: "Example".to_owned(),
            session: Session {
                tool: Tool::Codex,
                id: "session".to_owned(),
                last_active_ms: Some(100),
                tokens: part(100),
                models: Default::default(),
                projects: Default::default(),
                local_cost: SessionCost {
                    usd: 0.01,
                    unpriced: 0,
                },
                native_total: None,
                recorded_calls: None,
                metadata: Default::default(),
            },
        };
        let graph = Graph::sessions(
            "This device",
            Usage {
                tokens: Some(100),
                ..Usage::default()
            },
            &[first, second],
            &[(&row, State::Running)],
        );
        assert_eq!(graph.hubs.len(), 2);
        assert!(graph.active_workspaces.is_empty());
        assert_eq!(graph.device_workspace, None);
        assert_eq!(graph.endpoints.len(), 1);
        assert_eq!(graph.endpoints[0].active_count, 1);
        assert_eq!(
            graph
                .first
                .iter()
                .map(|edge| edge.tokens)
                .collect::<Vec<_>>(),
            [70, 30]
        );
        assert_eq!(
            graph
                .second
                .iter()
                .map(|edge| edge.tokens)
                .collect::<Vec<_>>(),
            [70, 30]
        );
        assert!(
            graph
                .first
                .iter()
                .chain(&graph.second)
                .all(|edge| !edge.active)
        );
    }
}
