use super::{
    Calendar, Config, ProjectRoots, Projects, Session, TitleCache, agent_sources, project_entries,
    read_projects, read_usage, session_source_roots,
};
use crate::projects::{ProjectRange, ProjectReport};
use crate::session_history::default_title;
use std::collections::BTreeMap;
use std::sync::Arc;

const TITLE_CANDIDATES: usize = 48;
const RELATED_ROWS: usize = 6;

pub struct WorkReport {
    pub(crate) projects: Arc<ProjectReport>,
    pub(crate) sessions: Vec<Row>,
    pub(super) more_titles: bool,
    related: Vec<Vec<usize>>,
}

impl WorkReport {
    pub(crate) fn related_sessions(&self, workspace: usize) -> impl Iterator<Item = &Row> {
        self.related[workspace]
            .iter()
            .map(|&index| &self.sessions[index])
    }
}

pub(crate) struct Row {
    pub(crate) session: Session,
    pub(crate) title: String,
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
    let scanner_titles: BTreeMap<_, _> = report
        .sessions
        .iter()
        .filter_map(|entry| {
            let title = entry.title.as_deref()?.trim();
            (!entry.client.is_core() && !title.is_empty()).then(|| {
                (
                    (entry.client, entry.session_id.clone()),
                    title.chars().take(160).collect::<String>(),
                )
            })
        })
        .collect();
    let usage = read_usage(report, calendar.day, Some(&folders), None)?;
    let candidates = &usage.sessions[..usage.sessions.len().min(TITLE_CANDIDATES)];
    let mut catalog = titles.scan(
        config,
        session_source_roots(config, agents, &cancelled),
        candidates,
        &cancelled,
    );
    titles.scan_detail_titles(config, &mut catalog, std::iter::empty(), &cancelled);
    if cancelled() {
        return Err("Dashboard work check stopped.");
    }
    let sessions: Vec<_> = usage
        .sessions
        .into_iter()
        .map(|session| {
            let key = (session.tool, session.id.clone());
            let title = catalog
                .sources
                .remove(&key)
                .and_then(|source| source.title)
                .or_else(|| scanner_titles.get(&key).cloned())
                .unwrap_or_else(|| default_title(&session));
            Row { session, title }
        })
        .collect();
    let positions: BTreeMap<_, _> = sessions
        .iter()
        .enumerate()
        .map(|(index, row)| ((row.session.tool, row.session.id.as_str()), index))
        .collect();
    let related = projects
        .rows
        .iter()
        .map(|project| {
            let mut rows: Vec<_> = project
                .session_keys()
                .filter_map(|key| positions.get(&key).copied())
                .collect();
            if rows.len() > RELATED_ROWS {
                rows.select_nth_unstable(RELATED_ROWS);
                rows.truncate(RELATED_ROWS);
            }
            rows.sort_unstable();
            rows
        })
        .collect();
    Ok(WorkReport {
        projects: Arc::new(projects),
        sessions,
        more_titles: catalog.more_titles,
        related,
    })
}
