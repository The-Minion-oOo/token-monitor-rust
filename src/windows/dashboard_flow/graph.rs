use super::super::dashboard_work::{self, Rows};
use super::super::device_work::Device;
use crate::desktop_locale::Language;
use crate::session_activity::State;
use crate::session_history::GroupKind;
use crate::usage::{Session, Tool, WorkReport};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use super::super::dashboard_attribution::{self, Key as AttributionKey};
use super::shown::Place;

const HUB_CAP: usize = 32;
const END_CAP: usize = dashboard_work::KEPT;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::windows) enum Key {
    Device,
    ScopedDevice(Option<String>),
    Workspace(Option<String>),
    Session(Tool, String),
    /// Sessions that share a card, with the one that started the others.
    Group(GroupKind, Tool, String),
    Tool(Tool),
    Model(String),
    Unclassified,
}

impl Key {
    pub(super) fn display_id(&self) -> (&str, &str, &str) {
        match self {
            Self::Device => ("device", "", ""),
            Self::ScopedDevice(None) => ("device", "local", ""),
            Self::ScopedDevice(Some(id)) => ("device", "peer", id),
            Self::Workspace(Some(key)) => ("workspace", "recorded", key),
            Self::Workspace(None) => ("workspace", "unassigned", ""),
            Self::Session(tool, key) => ("session", tool.id(), key),
            Self::Group(_, tool, key) => ("group", tool.id(), key),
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
    /// Tokens for each tool, most first.
    Workspace(Vec<(Tool, u128)>),
    Session {
        /// Position in the report's entries.
        entry: usize,
        state: State,
        finished: bool,
        workspace: Option<String>,
    },
    Attribution,
}

/// One row of a card's details.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Source {
    pub(super) label: String,
    pub(super) key: Key,
    pub(super) tokens: u128,
}

impl Source {
    fn tool(tool: Tool, tokens: u128) -> Self {
        Self {
            label: tool.name().to_owned(),
            key: Key::Tool(tool),
            tokens,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Node {
    pub(super) key: Key,
    pub(super) label: String,
    pub(super) usage: Usage,
    pub(super) accent: Option<Tool>,
    pub(super) active_count: usize,
    /// Its device stopped reporting.
    pub(super) stale: bool,
    /// The project a device works on.
    pub(super) place: Option<String>,
    pub(super) sources: Vec<Source>,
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
    /// Where the work is now. A session can have run in other workspaces before.
    #[serde(skip)]
    pub(super) current: bool,
}

/// A session with the subagents it started.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Branches {
    pub(super) place: Place,
    pub(super) subagents: Vec<Subagent>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Subagent {
    pub(super) place: Place,
    /// Position in the report's sessions.
    pub(super) session: usize,
    pub(super) state: State,
    pub(super) active: bool,
    pub(super) tokens: u64,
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
    scoped_devices: Vec<Node>,
    pub(super) endpoint_devices: Option<Vec<Option<usize>>>,
    pub(super) hubs: Vec<Node>,
    /// The rank of each workspace's latest session. Without one only subagents worked there.
    pub(super) recent: Vec<Option<usize>>,
    pub(super) endpoints: Vec<Node>,
    /// The subagents of each session, in the order of the endpoints.
    pub(super) branches: Vec<Branches>,
    /// How many there are, with those beyond the limit.
    pub(super) total_endpoints: usize,
    /// How many conversations there are. Background reviews aren't one.
    pub(super) conversations: Option<usize>,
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
                stale: false,
                place: None,
                sources: Vec::new(),
                details: Details::Device,
            },
            scoped_devices: Vec::new(),
            endpoint_devices: None,
            hubs: Vec::new(),
            recent: Vec::new(),
            endpoints: Vec::new(),
            branches: Vec::new(),
            total_endpoints: 0,
            conversations: None,
            first: Vec::new(),
            second: Vec::new(),
            active_workspaces: BTreeSet::new(),
            device_workspace: None,
        }
    }

    pub(super) fn devices(&self) -> &[Node] {
        if self.scoped_devices.is_empty() {
            std::slice::from_ref(&self.device)
        } else {
            &self.scoped_devices
        }
    }

    pub(super) fn connects_endpoint(&self, device: usize, endpoint: usize) -> bool {
        self.endpoint_devices
            .as_ref()
            .is_none_or(|owners| owners.get(endpoint) == Some(&Some(device)))
    }

    pub(super) fn set_devices(
        &mut self,
        devices: &[Device],
        report: Option<&WorkReport>,
        language: Language,
        now: std::time::Instant,
        current: bool,
    ) {
        let projects: BTreeMap<_, _> = report
            .into_iter()
            .flat_map(|report| &report.projects.rows)
            .map(|project| (&project.key, project))
            .collect();
        self.endpoint_devices = report.map(|report| {
            self.endpoints
                .iter()
                .map(|endpoint| {
                    let Details::Session { entry, .. } = endpoint.details else {
                        return None;
                    };
                    let owner = report.entry_device(report.entries.get(entry)?)?;
                    devices
                        .iter()
                        .position(|device| device.name.as_ref().map(|(id, _)| id.as_str()) == owner)
                })
                .collect()
        });
        self.first.clear();
        self.device_workspace = None;
        self.scoped_devices = devices
            .iter()
            .enumerate()
            .map(|(from, device)| {
                let (owner, name) = device.name.as_ref().map_or(
                    (
                        None,
                        language.text(crate::desktop_locale::Text::DashboardThisDevice),
                    ),
                    |(id, name)| (Some(id), name.as_str()),
                );
                let tools = device
                    .usage
                    .tools
                    .unwrap_or_else(crate::usage::empty_tool_counts);
                let live = current && device.live_rate(now).is_some_and(|rate| rate > 0.0);
                let live_tool = live
                    && device.usage.tokens == Some(tools.iter().sum())
                    && tools.iter().filter(|&&tokens| tokens > 0).count() == 1;
                for (to, hub) in self.hubs.iter().enumerate() {
                    let (tokens, tool, active) = match &hub.key {
                        Key::Workspace(key) => {
                            let Some(project) = projects.get(key) else {
                                continue;
                            };
                            let tokens = match owner {
                                Some(id) => project.devices.get(id).copied(),
                                None => project
                                    .devices
                                    .values()
                                    .try_fold(project.tokens.total(), |total, &peer| {
                                        total.checked_sub(peer)
                                    }),
                            };
                            (
                                tokens.unwrap_or_default().into(),
                                None,
                                current && device.work.projects.contains(&hub.label),
                            )
                        }
                        Key::Tool(tool) => (tools[tool.index()], Some(*tool), live_tool),
                        _ => continue,
                    };
                    if tokens > 0 {
                        self.first.push(Edge {
                            from,
                            to,
                            tokens,
                            active,
                            tool,
                            current: true,
                        });
                    }
                }
                let price = device.usage.price;
                Node {
                    key: Key::ScopedDevice(owner.cloned()),
                    label: name.to_owned(),
                    usage: Usage {
                        tokens: device.usage.tokens,
                        cost: price.map(|(usd, _, _)| usd),
                        unpriced: price.map_or(0, |(_, _, unpriced)| unpriced),
                    },
                    accent: None,
                    active_count: device.work.active,
                    stale: device.stale,
                    place: device.work.latest.clone(),
                    sources: largest(
                        Tool::ALL
                            .into_iter()
                            .zip(tools)
                            .filter(|&(_, tokens)| tokens > 0)
                            .map(|(tool, tokens)| Source::tool(tool, tokens)),
                    ),
                    details: Details::Device,
                }
            })
            .collect();
        if self.kind == Kind::Tools {
            let active: BTreeSet<_> = self
                .first
                .iter()
                .filter_map(|edge| edge.active.then_some(edge.to))
                .collect();
            for (index, hub) in self.hubs.iter_mut().enumerate() {
                hub.active_count = usize::from(active.contains(&index));
            }
        }
    }

    /// The device is known to have used nothing.
    pub(super) fn is_blank(&self) -> bool {
        self.device.usage.tokens == Some(0) && self.hubs.is_empty() && self.endpoints.is_empty()
    }

    pub(super) fn sessions(
        label: &str,
        language: Language,
        usage: Usage,
        report: &WorkReport,
        rows: &Rows,
    ) -> Self {
        let projects = &report.projects.rows;
        let mut graph = Self::empty(Kind::Sessions, label, usage, rows.active);
        graph.conversations = Some(report.conversation_count());
        let sessions = || {
            let sessions = report.sessions.iter().enumerate();
            sessions.map(|(index, row)| {
                let session = &row.session;
                let active = rows.state(index) != State::Idle;
                let key = (session.tool, session.id.as_str());
                (key, active, session.last_active_ms)
            })
        };
        let active: BTreeSet<_> = sessions()
            .filter(|(_, active, _)| *active)
            .map(|(key, ..)| key)
            .collect();
        let mut active_locations = BTreeMap::new();
        let latest = sessions()
            .filter(|(.., seen)| seen.is_some())
            .max_by_key(|&(_, active, seen)| (active, seen))
            .map(|(key, ..)| key);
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

        let mut tools = BTreeMap::<Tool, u128>::new();
        for (&tool, count) in projects.iter().flat_map(|project| &project.tools) {
            *tools.entry(tool).or_default() += u128::from(count.total());
        }
        graph.device.sources = largest(
            tools
                .into_iter()
                .map(|(tool, tokens)| Source::tool(tool, tokens)),
        );

        let mut workspaces: Vec<_> = projects
            .iter()
            .enumerate()
            .map(|(index, project)| {
                let active_count = rows.active_in.get(&index).copied().unwrap_or(0);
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
            let mut tools: Vec<_> = project
                .tools
                .iter()
                .map(|(&tool, count)| (tool, u128::from(count.total())))
                .filter(|(_, tokens)| *tokens > 0)
                .collect();
            tools.sort_unstable_by_key(|&(tool, tokens)| (Reverse(tokens), tool));
            graph.hubs.push(Node {
                key: Key::Workspace(project.key.clone()),
                label: project.name.clone(),
                usage: Usage::from_session(tokens, &project.cost),
                accent,
                active_count,
                stale: false,
                place: None,
                sources: largest(
                    tools
                        .iter()
                        .map(|&(tool, tokens)| Source::tool(tool, tokens)),
                ),
                details: Details::Workspace(tools),
            });
            graph.first.push(Edge {
                from: 0,
                to: index,
                tokens: tokens.into(),
                active: active_count > 0,
                tool: accent,
                current: true,
            });
            for (tool, id, tokens) in project.session_amounts() {
                let active = active_locations.get(&(tool, id)) == Some(&Some(project_index));
                links
                    .entry((tool, id))
                    .or_default()
                    .push((index, tokens, active));
            }
        }
        graph.recent = vec![None; graph.hubs.len()];
        graph.total_endpoints = rows.top.len();
        for (rank, row) in rows.top.iter().enumerate() {
            let first = &report.sessions[report.entries[row.entry].members[0]].session;
            let own = links.get(&(first.tool, first.id.as_str()));
            for &(hub, ..) in own.into_iter().flatten() {
                graph.recent[hub].get_or_insert(rank);
            }
        }
        for row in rows.top.iter().take(END_CAP) {
            let entry = &report.entries[row.entry];
            let mut memberships = BTreeMap::<usize, (u64, bool, bool)>::new();
            for (place, &member) in entry.members.iter().enumerate() {
                let session = &report.sessions[member].session;
                let own = links.get(&(session.tool, session.id.as_str()));
                // The first session stands for a group. Older ones only say where it once ran.
                let current = place == 0 || rows.state(member) != State::Idle;
                for &(hub, tokens, active) in own.into_iter().flatten() {
                    let link = memberships.entry(hub).or_default();
                    link.0 += tokens;
                    link.1 |= active;
                    link.2 |= current;
                }
            }
            let Some((&home, _)) = memberships.iter().max_by_key(|(_, link)| link.0) else {
                continue;
            };
            let target = graph.endpoints.len();
            let first = &report.sessions[entry.members[0]].session;
            let id = first.id.clone();
            let place = |session: &Session| (session.tool, session.id.clone());
            let subagents = entry.members.iter().skip(1).map(|&member| {
                let session = &report.sessions[member].session;
                let state = rows.state(member);
                Subagent {
                    place: place(session),
                    session: member,
                    state,
                    active: state != State::Idle,
                    tokens: session.total(),
                }
            });
            let started = entry.kind == Some(GroupKind::Subagents);
            graph.branches.push(Branches {
                place: place(first),
                subagents: subagents.filter(|_| started).collect(),
            });
            graph.endpoints.push(Node {
                key: match entry.kind {
                    Some(kind) => Key::Group(kind, first.tool, id),
                    None => Key::Session(first.tool, id),
                },
                label: dashboard_work::entry_title(language, report, entry).to_owned(),
                usage: Usage::from_session(report.tokens(entry), &report.usage(entry).local_cost),
                accent: Some(first.tool),
                active_count: usize::from(row.state != State::Idle),
                stale: false,
                place: None,
                sources: Vec::new(),
                details: Details::Session {
                    entry: row.entry,
                    state: row.state,
                    finished: row.finished,
                    workspace: Some(graph.hubs[home].label.clone()),
                },
            });
            for (hub, (tokens, active, current)) in memberships {
                graph.second.push(Edge {
                    from: hub,
                    to: target,
                    tokens: tokens.into(),
                    active,
                    tool: Some(first.tool),
                    current,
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
            .filter_map(|row| Some((row.tool?, row)))
            .collect();
        tools.sort_by_key(|&(tool, row)| (Reverse(row.usage.tokens), tool));
        graph.device.sources = largest(
            tools
                .iter()
                .map(|&(tool, row)| Source::tool(tool, row.usage.tokens)),
        );
        let mut positions = BTreeMap::new();
        for (tool, row) in tools.into_iter().take(HUB_CAP) {
            let index = graph.hubs.len();
            let models = attribution.links.get(&tool);
            positions.insert(tool, index);
            graph.hubs.push(Node {
                key: Key::Tool(tool),
                label: row.label.clone(),
                usage: Usage::from_attribution(row),
                accent: Some(tool),
                active_count: usize::from(live_rate),
                stale: false,
                place: None,
                sources: largest(models.into_iter().flatten().map(|value| Source {
                    label: value.label.clone(),
                    key: match &value.key {
                        AttributionKey::Model(model) => Key::Model(model.clone()),
                        _ => Key::Unclassified,
                    },
                    tokens: value.usage.tokens,
                })),
                details: Details::Attribution,
            });
            graph.first.push(Edge {
                from: 0,
                to: index,
                tokens: row.usage.tokens,
                active: live_rate,
                tool: Some(tool),
                current: true,
            });
        }
        let mut models: Vec<_> = attribution
            .models
            .iter()
            .filter(|row| row.usage.tokens > 0)
            .collect();
        models.sort_by_key(|row| (Reverse(row.usage.tokens), row.label.as_str()));
        let known = models.len();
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
                            current: false,
                        });
                    }
                    Some(Source::tool(tool, value.usage.tokens))
                })
                .collect::<Vec<_>>();
            graph.endpoints.push(Node {
                key: Key::Model(key.clone()),
                label: row.label.clone(),
                usage: Usage::from_attribution(row),
                accent: row.tool,
                active_count: 0,
                stale: false,
                place: None,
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
                    unknown.push(Source::tool(*tool, unmatched));
                    graph.second.push(Edge {
                        from: hub,
                        to: target,
                        tokens: unmatched,
                        active: false,
                        tool: Some(*tool),
                        current: false,
                    });
                }
            }
            if !unknown.is_empty() {
                graph.endpoints.push(Node {
                    key: Key::Unclassified,
                    label: unknown_model.to_owned(),
                    usage: Usage {
                        tokens: Some(unknown.iter().map(|row| row.tokens).sum()),
                        ..Usage::default()
                    },
                    accent: None,
                    active_count: 0,
                    stale: false,
                    place: None,
                    sources: largest(unknown),
                    details: Details::Attribution,
                });
            }
        }
        graph.total_endpoints = known.max(graph.endpoints.len());
        graph
    }
}

fn largest(values: impl IntoIterator<Item = Source>) -> Vec<Source> {
    let mut rows: Vec<_> = values.into_iter().filter(|row| row.tokens > 0).collect();
    rows.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.label.cmp(&b.label)));
    rows.truncate(3);
    rows
}

#[cfg(test)]
pub(super) mod fixture {
    use super::*;

    pub(in super::super) struct Work<'a> {
        pub(in super::super) id: &'a str,
        pub(in super::super) running: bool,
        pub(in super::super) hub: usize,
        /// Whether each of its subagents runs.
        pub(in super::super) subagents: Vec<bool>,
    }

    /// Sessions of one device, the most recent first.
    pub(in super::super) fn graph(work: &[Work<'_>]) -> Graph {
        let node = |key: Key, active_count: usize, details: Details| Node {
            key,
            label: String::new(),
            usage: Usage::default(),
            accent: None,
            active_count,
            stale: false,
            place: None,
            sources: Vec::new(),
            details,
        };
        let running = work.iter().filter(|own| own.running).count();
        let mut graph = Graph::empty(Kind::Sessions, "Desk", Usage::default(), running);
        graph.total_endpoints = work.len();
        for hub in 0..=work.iter().map(|own| own.hub).max().unwrap_or(0) {
            let own = work.iter().filter(|own| own.hub == hub && own.running);
            let key = Key::Workspace(Some(hub.to_string()));
            let active_count = own.count();
            let details = Details::Workspace(Vec::new());
            graph.hubs.push(node(key, active_count, details));
            let recent = work.iter().position(|own| own.hub == hub);
            graph.recent.push(recent);
            graph.first.push(Edge {
                from: 0,
                to: hub,
                tokens: 1,
                active: active_count > 0,
                tool: None,
                current: true,
            });
        }
        for (entry, own) in work.iter().enumerate() {
            let state = |active| {
                if active { State::Running } else { State::Idle }
            };
            let details = Details::Session {
                entry,
                state: state(own.running),
                finished: false,
                workspace: None,
            };
            let key = Key::Session(Tool::Codex, own.id.to_owned());
            graph
                .endpoints
                .push(node(key, usize::from(own.running), details));
            let subagents = own.subagents.iter().enumerate();
            graph.branches.push(Branches {
                place: (Tool::Codex, own.id.to_owned()),
                subagents: subagents
                    .map(|(session, &active)| Subagent {
                        place: (Tool::Codex, format!("{}/{session}", own.id)),
                        session,
                        state: state(active),
                        active,
                        tokens: 10,
                    })
                    .collect(),
            });
            graph.second.push(Edge {
                from: own.hub,
                to: entry,
                tokens: 1,
                active: own.running,
                tool: None,
                current: true,
            });
        }
        graph
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_activity::Live;
    use crate::usage::HomeSession;
    use crate::usage::dashboard_work_fixture::{NOW_MS, report};
    use crate::windows::dashboard_window::DeviceUsage;
    use std::sync::Arc;

    #[test]
    fn scoped_tool_routes_follow_each_device_and_keep_its_id() {
        let device = |id: &str, codex, claude| Device {
            name: Some((id.to_owned(), "Workstation".into())),
            kind: crate::device_kind::Kind::Desktop,
            system: String::new(),
            stale: false,
            observed_at: None,
            usage: DeviceUsage::from_local(
                Some(codex + claude),
                None,
                None,
                Some(crate::usage::core_counts(codex, claude)),
            ),
            rate: None,
            work: Default::default(),
        };
        let counts = crate::usage::core_counts(10, 20);
        let attribution =
            dashboard_attribution::Frame::scoped(Some(30), Some(counts), None, &Default::default());
        let mut graph = Graph::tools(
            "Fleet",
            "Unknown",
            Usage {
                tokens: Some(30),
                ..Default::default()
            },
            &attribution,
            false,
        );
        let now = std::time::Instant::now();
        let mut devices = [device("first", 10, 0), device("second", 0, 20)];
        devices[0].rate = Some((
            crate::live_rate::Rate::from(crate::live_rate::Counters {
                timed_tokens: 10,
                timed_output_tokens: 8,
                total_duration_ms: 1000,
            }),
            now + std::time::Duration::from_secs(2),
        ));
        graph.set_devices(&devices, None, Language::default(), now, true);
        for (node, id) in graph.devices().iter().zip(["first", "second"]) {
            assert_eq!(node.key, Key::ScopedDevice(Some(id.to_owned())));
        }
        let links: Vec<_> = graph
            .first
            .iter()
            .map(|edge| {
                (
                    &graph.devices()[edge.from].key,
                    &graph.hubs[edge.to].key,
                    edge.tokens,
                )
            })
            .collect();
        assert_eq!(
            links,
            [
                (
                    &Key::ScopedDevice(Some("first".into())),
                    &Key::Tool(Tool::Codex),
                    10
                ),
                (
                    &Key::ScopedDevice(Some("second".into())),
                    &Key::Tool(Tool::Claude),
                    20
                ),
            ]
        );
        let first = &graph.first[0];
        let second = &graph.first[1];
        use super::super::frame::{Spot, related};
        let shown = super::super::shown::shown(&graph, Default::default(), &mut Default::default());
        let first_device = Spot::Device(first.from);
        let joined = |spot| related(&graph, &shown, first_device, spot);
        assert!(joined(Spot::Hub(first.to)));
        assert!(!joined(Spot::Device(second.from)));
        assert!(!joined(Spot::Hub(second.to)));
        assert!(first.active);
        assert!(!second.active);
        assert_eq!(graph.hubs[first.to].active_count, 1);
        assert_eq!(graph.hubs[second.to].active_count, 0);

        graph.set_devices(&devices, None, Language::default(), now, false);
        assert!(graph.first.iter().all(|edge| !edge.active));
        assert!(graph.hubs.iter().all(|hub| hub.active_count == 0));
    }

    #[test]
    fn groups_share_a_card_and_a_split_session_keeps_exact_route_amounts() {
        let report = report();
        let split = report.sessions.iter().find(|row| row.session.id == "split");
        let live = Live {
            state: State::Running,
            ..Default::default()
        };
        let mut split = HomeSession::fixture(&split.unwrap().session, Default::default(), live);
        split.last_active_ms = Some(NOW_MS);
        let live: Arc<[HomeSession]> = Arc::new([split]);
        let folder = tempfile::tempdir().unwrap();
        let mut rows = Rows::default();
        rows.update(
            &dashboard_work::Data {
                report: Some(&report),
                error: false,
                totals: None,
                range_total: None,
                range_cost: None,
                parts: None,
                attribution: None,
                live: &live,
                current: true,
                rate: None,
                aliases: &Default::default(),
                devices: None,
                display: crate::windows::currency::Settings::open(folder.path()).display(),
                now: chrono::DateTime::from_timestamp_millis(NOW_MS).unwrap(),
            },
            &egui::Context::default(),
        );
        let graph = Graph::sessions(
            "This device",
            Language::default(),
            Usage::default(),
            &report,
            &rows,
        );
        let hubs: Vec<_> = graph.hubs.iter().map(|hub| hub.label.as_str()).collect();
        assert_eq!(hubs, ["shop", "docs"]);
        // It doesn't say in which of its workspaces it runs.
        assert!(graph.active_workspaces.is_empty());
        assert_eq!(graph.device_workspace, None);
        let links = |target: usize| {
            let links = graph.second.iter().filter(move |edge| edge.to == target);
            links.map(|edge| edge.tokens).collect::<Vec<_>>()
        };
        let ends: Vec<_> = graph
            .endpoints
            .iter()
            .enumerate()
            .map(|(index, node)| (node.label.as_str(), node.active_count, links(index)))
            .collect();
        assert_eq!(
            ends,
            [
                ("docs", 1, vec![1_000, 550]),
                ("Codex Auto Review", 0, vec![40, 60]),
                ("Ship the basket page", 0, vec![3_000]),
            ]
        );
        // Background reviews have a card but aren't a conversation.
        assert_eq!(graph.conversations, Some(2));
        let routes = || graph.first.iter().chain(&graph.second);
        assert!(routes().all(|edge| !edge.active));
        assert_eq!(
            graph.first.iter().map(|edge| edge.tokens).sum::<u128>(),
            4_650
        );
    }
}
