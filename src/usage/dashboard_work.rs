use super::{
    ByTool, Calendar, Config, ProjectRoots, Projects, Session, TitleCache, Tool, agent_sources,
    empty_tool_counts, project_entries, read_projects, read_usage, remove_titles,
    session_source_roots,
};
use crate::projects::{ProjectRange, ProjectReport};
use crate::session_activity::Setup;
use crate::session_history::{GroupKind, group_sessions};
use crate::transcripts::Sources;
use std::sync::Arc;

const TITLE_CANDIDATES: usize = 48;

pub struct WorkReport {
    pub(crate) projects: Arc<ProjectReport>,
    pub(crate) sessions: Vec<Row>,
    pub(crate) remote_activity: std::collections::BTreeMap<usize, super::device_work::Activity>,
    /// The latest model and effort of each session.
    pub(crate) setups: Vec<Setup>,
    /// The rows of the session list, in no order.
    pub(crate) entries: Vec<Entry>,
    /// Sessions of each tool, without the ones that ran in the background.
    pub(crate) conversations: ByTool<usize>,
    pub(super) more_titles: bool,
}

#[derive(Clone)]
pub(crate) struct Row {
    pub(crate) session: Session,
    pub(crate) title: String,
    /// The reporting device. No owner means the session came from this computer.
    pub(crate) owner: Option<Arc<str>>,
}

impl Row {
    /// The title the session was given, or nothing when it goes by its project or ID.
    pub(crate) fn recorded_title(&self) -> &str {
        if self.title == untitled(&self.session, self.owner.is_some()) {
            ""
        } else {
            &self.title
        }
    }

    pub(super) fn set_owner(&mut self, owner: Arc<str>) {
        if self.recorded_title().is_empty() {
            self.title = untitled(&self.session, true);
        }
        self.owner = Some(owner);
    }
}

/// One session, or the sessions that share a row.
#[derive(Clone)]
pub(crate) struct Entry {
    pub(crate) kind: Option<GroupKind>,
    /// Positions in `sessions`, the one that started the others first.
    pub(crate) members: Vec<usize>,
    /// What a group used together.
    pub(super) usage: Option<Session>,
}

impl WorkReport {
    pub(crate) fn conversation_count(&self) -> usize {
        self.conversations.iter().sum()
    }

    pub(crate) fn new(
        projects: ProjectReport,
        sessions: Vec<Session>,
        mut sources: Sources,
        more_titles: bool,
    ) -> Self {
        let (sessions, details): (Vec<_>, Vec<_>) = sessions
            .into_iter()
            .map(|mut session| {
                let key = (session.tool, session.id.clone());
                let source = sources.remove(&key).unwrap_or_default();
                let parent = session.metadata.parent.take();
                session.metadata.parent = parent.or(source.parent);
                let title = source.title.or_else(|| session.metadata.title.take());
                let title = title.unwrap_or_else(|| untitled(&session, false));
                (
                    Row {
                        session,
                        title,
                        owner: None,
                    },
                    (source.setup, source.review),
                )
            })
            .unzip();
        let rows = sessions.iter().map(|row| &row.session);
        let entries: Vec<_> = group_sessions(rows, |row| details[row].1)
            .into_iter()
            .map(|(kind, members, usage)| Entry {
                kind,
                members,
                usage,
            })
            .collect();
        let mut conversations = empty_tool_counts();
        for entry in &entries {
            if matches!(entry.kind, None | Some(GroupKind::Subagents)) {
                conversations[sessions[entry.members[0]].session.tool.index()] += 1;
            }
        }
        Self {
            projects: Arc::new(projects),
            sessions,
            remote_activity: Default::default(),
            setups: details.into_iter().map(|(setup, _)| setup).collect(),
            entries,
            conversations,
            more_titles,
        }
    }

    /// Projects without the sessions behind them.
    pub(super) fn of_projects(projects: Arc<ProjectReport>) -> Self {
        Self {
            projects,
            sessions: Vec::new(),
            remote_activity: Default::default(),
            setups: Vec::new(),
            entries: Vec::new(),
            conversations: empty_tool_counts(),
            more_titles: false,
        }
    }

    pub(crate) fn usage<'a>(&'a self, entry: &'a Entry) -> &'a Session {
        let first = &self.sessions[entry.members[0]].session;
        entry.usage.as_ref().unwrap_or(first)
    }

    pub(crate) fn tokens(&self, entry: &Entry) -> u64 {
        let members = entry.members.iter();
        members.map(|&row| self.sessions[row].session.total()).sum()
    }

    pub(crate) fn entry_device(&self, entry: &Entry) -> Option<Option<&str>> {
        let mut owners = entry
            .members
            .iter()
            .map(|&row| self.sessions[row].owner.as_deref());
        let first = owners.next()?;
        owners.all(|owner| owner == first).then_some(first)
    }

    /// The project of a session, or of a group whose sessions share one.
    pub(crate) fn project(&self, entry: &Entry) -> Option<&str> {
        let project = |member: usize| {
            let projects = &self.sessions[member].session.projects;
            projects.first().map(String::as_str)
        };
        let mut members = entry.members.iter().map(|&member| project(member));
        let first = members.next()?;
        if entry.kind == Some(GroupKind::Subagents) {
            return first;
        }
        first.filter(|_| members.all(|project| project == first))
    }
}

pub(super) fn scan(
    config: &Config,
    calendar: &Calendar,
    range: ProjectRange,
    titles: &mut TitleCache,
    agents: &agent_sources::AgentRoots,
    project_roots: &mut ProjectRoots,
    cancelled: impl Fn() -> bool,
) -> Result<WorkReport, &'static str> {
    let report = project_entries(config, calendar, range, &cancelled)?;
    let folders = Projects::read(&report, config, agents, titles, project_roots, &cancelled);
    let projects = read_projects(&report, &folders, calendar.day, range)?;
    let mut usage = read_usage(report, calendar.day, Some(&folders), None)?;
    let (candidates, rest) = usage
        .sessions
        .split_at(usage.sessions.len().min(TITLE_CANDIDATES));
    let mut catalog = titles.scan(
        config,
        session_source_roots(config, agents, &cancelled),
        candidates,
        &cancelled,
    );
    // Codex keeps its titles and reviews in one place, so every session can have them.
    let rest = rest.iter().filter(|session| session.tool == Tool::Codex);
    let rest = rest.map(|session| ((session.tool, session.id.clone()), Default::default()));
    catalog.sources.extend(rest);
    titles.scan_detail_titles(config, &mut catalog, std::iter::empty(), &cancelled);
    if cancelled() {
        return Err("Dashboard work check stopped.");
    }
    if config.hides_titles() {
        remove_titles(&mut usage.sessions, &mut catalog.sources);
    }
    Ok(WorkReport::new(
        projects,
        usage.sessions,
        catalog.sources,
        catalog.more_titles,
    ))
}

/// A session without a title goes by its project, or the end of its ID.
fn untitled(session: &Session, peer: bool) -> String {
    session.projects.first().cloned().unwrap_or_else(|| {
        let id = session.id.rsplit(['/', '\\']).next().unwrap_or(&session.id);
        let hash = peer && id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit());
        if hash {
            id[..12].to_owned()
        } else {
            id.to_owned()
        }
    })
}

/// A generated scan with a group of subagents, two reviews and a session in two folders.
#[cfg(test)]
pub(crate) mod fixture {
    use super::*;
    use crate::transcripts::SessionSource;
    use serde_json::{Value, json};
    use std::collections::BTreeMap;

    pub(crate) const NOW_MS: i64 = 1_780_000_000_000;

    pub(crate) fn scan() -> (ProjectReport, Vec<Session>, Sources) {
        let entry = |tool: &str, id: &str, model: &str, folder: &str, tokens: [u64; 4], cost| {
            let [input, read, write, output] = tokens;
            json!({
                "client": tool, "sessionId": id, "model": model, "messageCount": 1,
                "workspaceKey": folder, "workspaceLabel": folder, "cost": cost,
                "input": input, "cacheRead": read, "cacheWrite": write, "output": output,
            })
        };
        let time = |tool: &str, id: &str, minutes: i64, title: &str, parent: &str| {
            json!({
                "client": tool, "sessionId": id, "title": title, "parentSessionId": parent,
                "lastActiveMs": NOW_MS - minutes * 60_000,
            })
        };
        let codex = "gpt-5.4-codex";
        let claude = "claude-sonnet-4-5";
        let folders = ["C:/work/shop", "C:/work/docs"];
        let paths = folders.map(|path| json!({"workspaceKey": path, "path": path}));
        let entries = [
            entry(
                "codex",
                "main",
                codex,
                folders[0],
                [600, 1_200, 0, 200],
                0.5,
            ),
            entry(
                "codex",
                "child",
                codex,
                folders[0],
                [300, 600, 0, 100],
                0.25,
            ),
            entry("codex", "review-1", codex, folders[0], [30, 0, 0, 10], 0.01),
            entry("codex", "review-2", codex, folders[1], [50, 0, 0, 10], 0.02),
            entry(
                "claude",
                "split",
                claude,
                folders[0],
                [100, 700, 100, 100],
                0.4,
            ),
            entry(
                "claude",
                "split",
                claude,
                folders[1],
                [50, 350, 50, 50],
                0.0,
            ),
            entry(
                "claude",
                "split",
                "claude-haiku-4-5",
                folders[1],
                [40, 0, 0, 10],
                0.1,
            ),
        ];
        let sessions = [
            time("codex", "main", 90, "Ship the basket page", ""),
            time("codex", "child", 60, "Check the totals", "main"),
            time("codex", "review-1", 50, "", ""),
            time("codex", "review-2", 40, "", ""),
            time("claude", "split", 30, "", ""),
        ];
        let data = json!({
            "groupBy": super::super::SESSION_WORKSPACE_GROUP,
            "entries": entries, "sessions": sessions, "workspaces": paths,
        });
        let dir = tempfile::tempdir().unwrap();
        let config = Config::fixture(dir.path());
        let report =
            |data: Value| -> super::super::Report { serde_json::from_value(data).unwrap() };
        let folders = Projects::read(
            &report(data.clone()),
            &config,
            &agent_sources::AgentRoots::default(),
            &mut TitleCache::default(),
            &mut ProjectRoots::new(&config),
            &|| false,
        );
        let day = chrono::DateTime::from_timestamp_millis(NOW_MS).unwrap();
        let day = day.date_naive();
        let projects = report(data.clone());
        let projects = read_projects(&projects, &folders, day, ProjectRange::AllTime).unwrap();
        let usage = read_usage(report(data), day, Some(&folders), None).unwrap();
        let review = |id: &str| {
            let source = SessionSource {
                review: true,
                ..Default::default()
            };
            ((Tool::Codex, id.to_owned()), source)
        };
        let sources = BTreeMap::from([review("review-1"), review("review-2")]);
        (projects, usage.sessions, sources)
    }

    pub(crate) fn report() -> Arc<WorkReport> {
        let (projects, sessions, sources) = scan();
        Arc::new(WorkReport::new(projects, sessions, sources, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_history::{SessionIndex, SessionRange};
    use crate::usage::HomeSession;

    #[test]
    fn the_list_home_and_the_dashboard_count_the_same_usage() {
        let report = fixture::report();
        let (projects, sessions, sources) = fixture::scan();
        let home: u128 = sessions
            .iter()
            .map(|session| HomeSession::fixture(session, Default::default(), Default::default()))
            .map(|session| session.tokens)
            .sum();
        let index = SessionIndex::new(sessions, sources);
        let range = SessionRange::AllDates;
        let list = index.period(range, projects.day);
        assert_eq!(home, 4_650);
        assert_eq!(list.total.tokens, home);
        assert_eq!(projects.headline.tokens, home);
        let cost = projects.headline.cost_usd.unwrap();
        assert!((cost - list.total.cost_usd).abs() < 1e-9);
        assert_eq!(projects.headline.unpriced_tokens, list.total.unpriced);

        let listed = index.search("", None, range, projects.day, &Default::default());
        let mut listed: Vec<_> = list
            .list_rows(listed)
            .into_iter()
            .map(|row| {
                list.groups.get(&row).map_or_else(
                    || {
                        let session = &index.rows[row].session;
                        (session.id.clone(), None, session.total())
                    },
                    |group| {
                        let head = &index.rows[group.members[0]].session;
                        (head.id.clone(), Some(group.kind), group.tokens)
                    },
                )
            })
            .collect();
        let mut shown: Vec<_> = report
            .entries
            .iter()
            .map(|entry| {
                let head = &report.sessions[entry.members[0]].session;
                (head.id.clone(), entry.kind, report.tokens(entry))
            })
            .collect();
        listed.sort_by(|a, b| a.0.cmp(&b.0));
        shown.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(shown, listed);
        assert_eq!(
            shown,
            [
                ("main".to_owned(), Some(GroupKind::Subagents), 3_000),
                ("review-2".to_owned(), Some(GroupKind::Reviews), 100),
                ("split".to_owned(), None, 1_550),
            ]
        );
        for (tool, tokens) in Tool::ALL.into_iter().zip(projects.totals) {
            let list = list.tools[tool.index()].map_or(0, |total| total.tokens);
            assert_eq!(list, tokens, "{tool:?}");
        }
        // Reviews ran in the background, so they aren't conversations.
        assert_eq!(report.conversations[Tool::Codex.index()], 1);
        assert_eq!(report.conversations[Tool::Claude.index()], 1);
        assert_eq!((report.entries.len(), report.conversation_count()), (3, 2));
        // The parent's folder speaks for its subagents. Reviews of two folders have none.
        let projects = report.entries.iter().map(|entry| report.project(entry));
        let mut projects: Vec<_> = projects.collect();
        projects.sort_unstable();
        assert_eq!(projects, [None, Some("docs"), Some("shop")]);
    }
}
