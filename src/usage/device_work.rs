//! The sessions and projects of other devices as the lists of the Dashboard and the recap show
//! them, with or without the ones of this computer.

use super::dashboard_work::{Entry, WorkReport};
use super::{HomeSession, Session, SessionCost, SessionMetadata, Tokens, Tool, empty_tool_counts};
use crate::hub::projects::Project as SharedProject;
use crate::hub_client::work::DeviceWork;
use crate::projects::{Project, ProjectRange, ProjectReport};
use crate::session_activity::{PromptCache, Setup};
use crate::transcripts::SessionSource;
use chrono::{DateTime, NaiveDate};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone, Copy)]
pub(crate) struct Activity {
    pub(crate) at: DateTime<chrono::Utc>,
    /// Whether the device says if a turn runs. Otherwise only the last use does.
    pub(crate) known: bool,
    /// What its app said, and when. That holds for a short time.
    pub(crate) seen: Option<(crate::session_activity::State, i64)>,
    pub(crate) cache: Option<PromptCache>,
    pub(crate) state: crate::session_activity::State,
    pub(crate) finished: bool,
    pub(crate) context: Option<crate::session_activity::Context>,
}

fn remote_activity(row: &Value, session: &Session) -> Option<Activity> {
    use crate::session_activity::State;
    if row["archived"].as_bool() == Some(true) {
        return None;
    }
    let at = DateTime::from_timestamp_millis(session.last_active_ms?)?;
    let ended = row["turnEnded"].as_bool();
    let waits = session.tool == Tool::Codex && row["waitingForInput"].as_bool() == Some(true);
    let state = match ended {
        Some(true) => State::Idle,
        _ if waits => State::Waiting,
        Some(false) => State::Running,
        None => State::Idle,
    };
    let time = |value: &Value| {
        let time = DateTime::parse_from_rfc3339(value.as_str()?).ok()?;
        Some(time.timestamp_millis())
    };
    let seen = &row["liveActivity"];
    let seen = match seen["state"].as_str() {
        Some("idle") => Some(State::Idle),
        Some("running") => Some(State::Running),
        Some("waiting") => Some(State::Waiting),
        _ => None,
    }
    .zip(time(&seen["observedAt"]));
    let cache = time(&row["promptCache"]["observedAt"])
        .zip(row["promptCache"]["ttlSeconds"].as_i64())
        .filter(|(_, seconds)| matches!(seconds, 300 | 1800 | 3600))
        .map(|(used_ms, seconds)| PromptCache { used_ms, seconds });
    let activity = Activity {
        at,
        known: ended.is_some() || waits,
        seen,
        cache,
        state,
        finished: ended == Some(true),
        context: row["contextTokens"]
            .as_u64()
            .zip(row["contextWindow"].as_u64())
            .and_then(|(tokens, window)| crate::session_activity::Context::new(tokens, window)),
    };
    let says = activity.known || activity.seen.is_some() || cache.is_some();
    (says || activity.context.is_some()).then_some(activity)
}

/// The title, the last model and its effort, if the device shares them.
fn read_source(row: &Value) -> SessionSource {
    SessionSource {
        title: crate::hub::titles::canonical_title(&row["title"]).filter(|title| !title.is_empty()),
        setup: Setup {
            model: (row["latestModel"].as_str())
                .filter(|model| !model.is_empty() && model.len() <= 256)
                .map(str::to_owned),
            effort: (row["reasoningEffort"].as_str()).and_then(crate::session_activity::effort),
        },
        ..SessionSource::default()
    }
}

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
        let mut owners = Vec::new();
        let mut sources = BTreeMap::new();
        let mut activity = BTreeMap::new();
        let mut shared = Projects::default();
        for work in devices {
            let owner = Arc::<str>::from(work.device.as_str());
            partial |= work.incomplete || work.projects.incomplete;
            for row in work.sessions.values() {
                match read_session(&work.device, row) {
                    Some(session) => {
                        if let Some(state) = remote_activity(row, &session) {
                            activity.insert(sessions.len(), state);
                        }
                        let key = (session.tool, session.id.clone());
                        sources.insert(key, read_source(row));
                        sessions.push(session);
                        owners.push(Arc::clone(&owner));
                    }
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
        let mut report = WorkReport::new(projects, sessions, sources, false);
        {
            report.remote_activity = activity;
        }
        for (row, owner) in report.sessions.iter_mut().zip(owners) {
            row.set_owner(owner);
        }
        if let Some(local) = local {
            report.add(local);
        }
        Self {
            report: Arc::new(report),
            partial,
        }
    }
}

/// The projects of this computer together with the ones of other devices.
pub(crate) fn joined_projects(
    local: &Arc<ProjectReport>,
    devices: &[Arc<DeviceWork>],
) -> Arc<ProjectReport> {
    let own = WorkReport::of_projects(Arc::clone(local));
    let joined = DevicesWork::new(Some(&own), devices, local.range, local.day);
    Arc::clone(&joined.report.projects)
}

impl WorkReport {
    /// The sessions of the other devices for the index of the Sessions page.
    pub(crate) fn device_sessions(
        &self,
    ) -> impl Iterator<Item = (Session, SessionSource, &Arc<str>)> {
        let rows = self.sessions.iter().zip(&self.setups);
        rows.filter_map(|(row, setup)| {
            let owner = row.owner.as_ref()?;
            let recorded = row.recorded_title();
            let named = (!recorded.is_empty()).then(|| recorded.to_owned());
            let source = SessionSource {
                title: named,
                setup: setup.clone(),
                ..SessionSource::default()
            };
            Some((row.session.clone(), source, owner))
        })
    }

    /// Fills in the projects of sessions on this computer.
    pub(crate) fn name_projects(&self, sessions: &mut [HomeSession]) {
        for session in sessions {
            let mut rows = self.sessions.iter().filter(|row| row.owner.is_none());
            let row = rows
                .find(|row| (row.session.tool, &row.session.id) == (session.key.0, &session.key.1));
            if let Some(project) = row.and_then(|row| row.session.projects.first()) {
                session.project = Some(project.clone());
            }
        }
    }

    /// The latest sessions of the other devices, for the list on Home.
    pub(crate) fn home_sessions(&self, most: usize) -> Vec<HomeSession> {
        let mut rows: Vec<_> = (self.sessions.iter().enumerate())
            .filter(|(_, row)| row.owner.is_some())
            .collect();
        rows.sort_by_key(|(_, row)| std::cmp::Reverse(row.session.last_active_ms));
        let rows = rows.into_iter().take(most);
        rows.map(|(index, row)| {
            HomeSession::shared(row, &self.setups[index], self.remote_activity.get(&index))
        })
        .collect()
    }

    /// Adds the sessions of another report.
    fn add(&mut self, other: &Self) {
        let first = self.sessions.len();
        self.sessions.extend(other.sessions.iter().cloned());
        self.remote_activity.extend(
            other
                .remote_activity
                .iter()
                .map(|(index, state)| (first + index, *state)),
        );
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
        // Prefix the owner's length so embedded slashes cannot make two keys equal.
        Some(format!("{}:{device}/{id}", device.len()))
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
    // The device doesn't have to tell the kinds of tokens.
    let kind = |name: &str| row[name].as_u64();
    let kinds = kind("cacheReadTokens").and_then(|cache_read| {
        let cache_write = kind("cacheWriteTokens").unwrap_or(0);
        let output = kind("outputTokens").unwrap_or(0);
        let known = cache_read.checked_add(cache_write)?.checked_add(output)?;
        Some(Tokens {
            input: tokens.checked_sub(known)?,
            output,
            cache_read,
            cache_write,
            ..Tokens::default()
        })
    });
    let models = row["models"].as_object().into_iter().flatten();
    let project = row["projectLabel"].as_str().and_then(SharedProject::of);
    Some(Session {
        tool,
        id: id(&row["sessionId"])?,
        last_active_ms: time(&row["lastUsedAt"]),
        tokens: kinds.unwrap_or_default(),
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
        native_total: kinds.is_none().then_some(tokens),
        recorded_calls: row["messageCount"].as_u64(),
        metadata: SessionMetadata {
            title: None,
            started_ms: time(&row["startedAt"]),
            parent: id(&row["parentSessionId"]).filter(|_| same_tool),
            ..SessionMetadata::default()
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[cfg(windows)]
    #[test]
    fn remote_sessions_need_explicit_activity_and_cannot_infer_it_from_time() {
        let mut row = json!({"sessionId":"fixture","client":"codex","lastUsedAt":"2026-12-28T11:00:00Z","totalTokens":42});
        let session = read_session("fixture-device", &row).unwrap();
        assert!(remote_activity(&row, &session).is_none());
        row["turnEnded"] = false.into();
        row["contextTokens"] = 50.into();
        assert!(remote_activity(&row, &session).unwrap().context.is_none());
        row["contextWindow"] = 200.into();
        let running = remote_activity(&row, &session).unwrap();
        assert_eq!(running.state, crate::session_activity::State::Running);
        assert_eq!(running.context.unwrap().percent_left(), 75);
        row["waitingForInput"] = true.into();
        assert_eq!(
            remote_activity(&row, &session).unwrap().state,
            crate::session_activity::State::Waiting
        );
        row["turnEnded"] = true.into();
        assert!(remote_activity(&row, &session).unwrap().finished);
        row["archived"] = true.into();
        assert!(remote_activity(&row, &session).is_none());
    }

    #[test]
    fn shared_sessions_keep_full_ids_while_labels_stay_short() {
        let first = "a".repeat(64);
        let second = format!("{}{}", "a".repeat(12), "b".repeat(52));
        let other = "c".repeat(64);
        let row = |id: &str, parent: Option<&str>| json!({"sessionId": id, "parentSessionId": parent, "client": "codex", "totalTokens": 10});
        let peer = |device: &str, sessions| {
            Arc::new(DeviceWork {
                device: device.to_owned(),
                sessions,
                projects: Default::default(),
                incomplete: false,
            })
        };
        let devices = [
            peer(
                "one",
                BTreeMap::from([
                    (first.clone(), row(&first, None)),
                    (second.clone(), row(&second, None)),
                    (other.clone(), row(&other, Some(&second))),
                ]),
            ),
            peer("two", BTreeMap::from([(first.clone(), row(&first, None))])),
        ];
        let day = NaiveDate::from_ymd_opt(2026, 12, 9).unwrap();
        let work = DevicesWork::new(None, &devices, ProjectRange::AllTime, day);
        let [first, second, child, other] = work.report.sessions.as_slice() else {
            panic!("missing shared sessions");
        };
        assert_eq!(first.title, second.title);
        assert_ne!(first.session.id, second.session.id);
        assert_ne!(first.session.id, other.session.id);
        assert_eq!(first.owner.as_deref(), Some("one"));
        assert_eq!(other.owner.as_deref(), Some("two"));
        assert_eq!(
            child.session.metadata.parent.as_deref(),
            Some(second.session.id.as_str())
        );
        assert_eq!(first.recorded_title(), "");
        assert_ne!(
            read_session("a", &row("b/c", None)).unwrap().id,
            read_session("a/b", &row("c", None)).unwrap().id,
        );
    }
}
