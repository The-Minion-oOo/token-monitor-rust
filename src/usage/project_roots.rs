//! Finds the project a folder belongs to, so every folder name a tool records for it is one project.

use super::wsl::RunningDistributions;
use super::{Config, Report, Tool, agent_sources::AgentRoots, session_source_roots};
use crate::profile_json;
use crate::transcripts::TitleCache;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const MAX_REMEMBERED: usize = 2000;

#[derive(Debug, Eq, PartialEq)]
pub(super) struct Project {
    /// The folder as first seen. Other spellings of it share this value.
    pub(super) path: String,
    pub(super) label: String,
}

/// Linked worktrees are often deleted once their branch lands, along with the files that name
/// their repository. Each one found is kept, so its older usage stays with that repository.
#[derive(Default)]
pub(super) struct ProjectRoots {
    file: PathBuf,
    /// Oldest first.
    remembered: Option<Vec<(String, String)>>,
    unsaved: bool,
    projects: BTreeMap<String, Arc<Project>>,
}

impl ProjectRoots {
    pub(super) fn new(config: &Config) -> Self {
        Self {
            file: config.state_root().join("project-roots.json"),
            ..Self::default()
        }
    }

    fn remembered(&mut self) -> &mut Vec<(String, String)> {
        self.remembered
            .get_or_insert_with(|| profile_json::read(&self.file).unwrap_or_default())
    }

    fn remember(&mut self, key: String, root: String) {
        let link = (key, root);
        let links = self.remembered();
        if !links.contains(&link) {
            links.retain(|(key, _)| *key != link.0);
            links.push(link);
            links.drain(..links.len().saturating_sub(MAX_REMEMBERED));
            self.unsaved = true;
        }
        // A failed write is tried again when a worktree is next resolved.
        if self.unsaved {
            self.unsaved = profile_json::write(&self.file, &self.remembered).is_err();
        }
    }

    fn project(&mut self, path: &str, running: &RunningDistributions) -> Option<Arc<Project>> {
        let (mut path, mut key) = spell(path)?;
        let folder = Path::new(&path);
        let root = (folder.is_absolute() && running.reaches(folder))
            .then(|| repository(folder))
            .flatten();
        let moved = match root {
            Some(root) if root == folder => None,
            Some(root) => {
                let root = root.to_str()?.to_owned();
                self.remember(key.clone(), root.clone());
                Some(root)
            }
            None => self
                .remembered()
                .iter()
                .find_map(|(from, root)| (*from == key).then(|| root.clone())),
        };
        if let Some(root) = moved {
            (path, key) = spell(&root)?;
        }
        let project = self.projects.entry(key).or_insert_with_key(|key| {
            let label = match key.as_bytes() {
                [drive, b':', b'/'] => format!("{}:\\", drive.to_ascii_uppercase() as char),
                b"/" => path.clone(),
                _ => path.rsplit('/').next().unwrap_or_default().to_owned(),
            };
            Arc::new(Project { path, label })
        });
        Some(Arc::clone(project))
    }
}

/// The folder with one spelling, and the same folder as a key that ignores case on Windows.
fn spell(path: &str) -> Option<(String, String)> {
    let path = path.trim().replace('\\', "/");
    let windows = matches!(path.as_bytes(), [drive, b':', b'/', ..] if drive.is_ascii_alphabetic())
        || path.starts_with("//");
    let root = path == "/" || (windows && path.len() == 3);
    let path = if root {
        path.as_str()
    } else {
        path.trim_end_matches('/')
    };
    (!path.is_empty() && !path.chars().any(char::is_control)).then(|| {
        let key = if windows {
            path.to_lowercase()
        } else {
            path.to_owned()
        };
        (path.to_owned(), key)
    })
}

/// The repository a linked worktree came from, or the folder itself. None if the files cannot say.
fn repository(folder: &Path) -> Option<PathBuf> {
    let git = folder.join(".git");
    if !fs::symlink_metadata(&git).ok()?.is_file() {
        return Some(folder.to_owned());
    }
    let link = read_link(&git)?;
    let Some(link) = link
        .lines()
        .find_map(|line| line.strip_prefix("gitdir:"))
        .map(str::trim)
        .filter(|link| !link.is_empty())
    else {
        return Some(folder.to_owned());
    };
    let git = folder.join(link);
    // A submodule has no such file and stays its own project.
    let common = read_link(&git.join("commondir"))?;
    let common = std::path::absolute(git.join(common.trim())).ok()?;
    if common.file_name().is_some_and(|name| name == ".git") {
        return common.parent().map(Path::to_owned);
    }
    Some(common)
}

fn read_link(path: &Path) -> Option<String> {
    let mut text = String::new();
    File::open(path)
        .ok()?
        .take(64 * 1024)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

/// The project of each workspace row in one report.
#[derive(Default)]
pub(super) struct Projects {
    workspaces: BTreeMap<String, Arc<Project>>,
    sessions: BTreeMap<(Tool, String), Arc<Project>>,
}

impl Projects {
    pub(super) fn read(
        report: &Report,
        config: &Config,
        agents: &AgentRoots,
        titles: &mut TitleCache,
        roots: &mut ProjectRoots,
        cancelled: &impl Fn() -> bool,
    ) -> Self {
        let running = RunningDistributions::default();
        let mut projects = Self::default();
        for workspace in &report.workspaces {
            if cancelled() {
                return projects;
            }
            if let Some(path) = &workspace.path
                && let Some(project) = roots.project(path, &running)
            {
                projects
                    .workspaces
                    .insert(workspace.workspace_key.clone(), project);
            }
        }
        // Without a path, the scanner's name for a workspace cannot say which folder it is. The
        // session's other rows can, or the folder its transcript recorded.
        let mut unknown = BTreeSet::new();
        for row in &report.entries {
            let Some(id) = row.session_id.as_ref().filter(|id| !id.is_empty()) else {
                continue;
            };
            let key = (row.client, id.clone());
            if let Some(project) = projects.workspace(row.workspace_key.as_deref()) {
                let project = Arc::clone(project);
                unknown.remove(&key);
                projects.sessions.entry(key).or_insert(project);
            } else if !projects.sessions.contains_key(&key) {
                unknown.insert(key);
            }
        }
        let folders = titles.working_folders(
            config,
            unknown,
            || session_source_roots(config, agents, cancelled),
            &running,
            cancelled,
        );
        for (key, folder) in folders {
            if let Some(project) = roots.project(&folder, &running) {
                projects.sessions.insert(key, project);
            }
        }
        projects
    }

    fn workspace(&self, key: Option<&str>) -> Option<&Arc<Project>> {
        self.workspaces.get(key?.trim())
    }

    pub(super) fn of(
        &self,
        workspace: Option<&str>,
        tool: Tool,
        session: Option<&str>,
    ) -> Option<&Project> {
        self.workspace(workspace)
            .or_else(|| self.sessions.get(&(tool, session?.to_owned())))
            .map(Arc::as_ref)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::projects::ProjectRange;
    use crate::usage::{read_projects, read_usage};
    use serde_json::{Value, json};
    use std::process::Command;

    struct Fixture {
        dir: tempfile::TempDir,
        config: Config,
        titles: TitleCache,
        roots: ProjectRoots,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let config = Config::fixture(dir.path());
            Self {
                roots: ProjectRoots::new(&config),
                titles: TitleCache::default(),
                config,
                dir,
            }
        }

        fn folder(&self, name: &str) -> String {
            let path = self.dir.path().join(name);
            fs::create_dir_all(&path).unwrap();
            path.to_str().unwrap().to_owned()
        }

        fn project(&mut self, path: &str) -> Arc<Project> {
            self.roots
                .project(path, &RunningDistributions::default())
                .unwrap()
        }

        fn read(&mut self, report: &Report) -> Projects {
            Projects::read(
                report,
                &self.config,
                &AgentRoots::default(),
                &mut self.titles,
                &mut self.roots,
                &|| false,
            )
        }

        fn claude(&self, folder: &str, id: &str, records: &[Value]) -> PathBuf {
            let folder = self.config.claude_home.join("projects").join(folder);
            fs::create_dir_all(&folder).unwrap();
            let lines: Vec<_> = records.iter().map(Value::to_string).collect();
            let path = folder.join(format!("{id}.jsonl"));
            fs::write(&path, lines.join("\n")).unwrap();
            path
        }
    }

    fn git(folder: &str, arguments: &[&str]) {
        let output = Command::new("git")
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(["-C", folder])
            .args(arguments)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "NUL")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }

    fn row(client: &str, session: &str, workspace: Option<&str>, input: u64) -> Value {
        json!({
            "client": client, "sessionId": session, "model": "example", "workspaceKey": workspace,
            "input": input, "output": 0, "cacheRead": 0, "cacheWrite": 0, "messageCount": 1
        })
    }

    fn report(entries: &[Value], workspaces: &[(&str, Option<&str>)]) -> Report {
        let workspaces: Vec<_> = workspaces
            .iter()
            .map(|(key, path)| match path {
                Some(path) => json!({"workspaceKey": key, "label": "decorated", "path": path}),
                None => json!({"workspaceKey": key, "label": "decorated"}),
            })
            .collect();
        serde_json::from_value(json!({
            "groupBy": super::super::SESSION_WORKSPACE_GROUP,
            "entries": entries,
            "workspaces": workspaces,
        }))
        .unwrap()
    }

    #[test]
    fn one_folder_has_one_spelling_and_the_last_part_as_its_name() {
        let mut fixture = Fixture::new();
        for (path, same, label) in [
            (r"Q:\Work\My-App\", "q:/work/my-app", "My-App"),
            ("q:/", r"Q:\", r"Q:\"),
            (r"\\server\share\Tools", "//SERVER/share/tools/", "Tools"),
            ("/home/me/app/", "/home/me/app", "app"),
            ("/", " / ", "/"),
        ] {
            let project = fixture.project(path);
            assert_eq!(project.label, label);
            assert!(Arc::ptr_eq(&project, &fixture.project(same)), "{same}");
        }
        let lower = fixture.project("/home/me/app");
        assert!(!Arc::ptr_eq(&lower, &fixture.project("/home/me/App")));
        for path in ["", "  ", "a\nb"] {
            assert!(
                fixture
                    .roots
                    .project(path, &RunningDistributions::default())
                    .is_none()
            );
        }
    }

    #[test]
    fn worktrees_belong_to_their_repository_even_after_removal() {
        let mut fixture = Fixture::new();
        let repo = fixture.folder("work/My-Repo");
        let linked = fixture.dir.path().join("trees/fix-login");
        let linked = linked.to_str().unwrap();
        git(&repo, &["init", "-q"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "start"]);
        git(&repo, &["worktree", "add", "-q", linked]);
        let module = fixture.folder("work/My-Repo/vendor/module");
        fs::create_dir_all(Path::new(&repo).join(".git/modules/module")).unwrap();
        fs::write(
            Path::new(&module).join(".git"),
            "gitdir: ../../.git/modules/module\n",
        )
        .unwrap();

        let project = fixture.project(&repo);
        assert_eq!(project.label, "My-Repo");
        assert_eq!(fixture.project(linked), project);
        assert_eq!(fixture.project(&module).label, "module");

        git(&repo, &["worktree", "remove", linked]);
        assert!(!Path::new(linked).exists());
        assert_eq!(fixture.project(linked), project);
        // A new run reads the saved link, whichever way the folder is written.
        fixture.roots = ProjectRoots::new(&fixture.config);
        let other = linked.replace('\\', "/").to_uppercase();
        assert_eq!(fixture.project(&other).label, "My-Repo");
        fixture.roots = ProjectRoots::default();
        assert_eq!(fixture.project(linked).label, "fix-login");
    }

    #[test]
    fn a_worktree_pointer_inside_wsl_stays_on_that_distribution() {
        let pointer = " /home/me/repo/.git";
        assert_eq!(
            Path::new("//wsl.localhost/Ubuntu/home/me/tree").join(pointer.trim()),
            Path::new(r"\\wsl.localhost\Ubuntu\home\me\repo\.git")
        );
    }

    #[test]
    fn every_name_for_a_folder_adds_up_to_one_project() {
        let mut fixture = Fixture::new();
        let app = fixture.folder("app");
        let slug = "C--Users-me-app";
        let removed = r"Q:\gone\Old-App";
        let removed_slug = "Q--gone-Old-App";
        let filler = json!({"type": "summary", "summary": "no folder here"});
        let turn = json!({"type": "user", "cwd": removed});
        fixture.claude(removed_slug, "removed", &[filler.clone(), turn]);
        fixture.claude("C--", "drive", &[json!({"cwd": "C:\\"})]);
        fixture.claude("unknown", "unknown", &[filler]);
        let report = report(
            &[
                row("claude", "one", Some(slug), 1),
                row("codex", "two", Some(&app), 2),
                row("claude", "removed", Some(removed_slug), 4),
                row("codex", "three", Some("q:/gone/old-app"), 8),
                row("claude", "drive", Some("C--"), 16),
                row("claude", "unknown", Some("unknown"), 32),
                // A session's other rows name its folder.
                row("codex", "two", None, 64),
            ],
            &[
                (slug, Some(&app)),
                (&app, Some(&app)),
                (removed_slug, None),
                ("q:/gone/old-app", Some("q:/gone/old-app")),
                ("C--", None),
                ("unknown", None),
            ],
        );
        let folders = fixture.read(&report);
        let day = chrono::NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        let projects = read_projects(&report, &folders, day, ProjectRange::AllTime).unwrap();
        let mut rows: Vec<_> = projects
            .rows
            .iter()
            .map(|row| (row.name.as_str(), row.tokens.total(), row.session_count()))
            .collect();
        rows.sort_unstable();
        assert_eq!(
            rows,
            [
                ("C:\\", 16, 1),
                ("Unassigned", 32, 1),
                ("app", 67, 2),
                ("old-app", 12, 2),
            ]
        );
        assert_eq!(projects.headline.tokens, 127);

        let usage = read_usage(report, day, Some(&folders), None).unwrap();
        let labels = |id: &str| {
            let session = usage.sessions.iter().find(|row| row.id == id).unwrap();
            session
                .projects
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
        };
        assert_eq!(labels("one"), ["app"]);
        assert_eq!(labels("two"), ["app"]);
        assert_eq!(labels("removed"), ["old-app"]);
        assert_eq!(labels("drive"), ["C:\\"]);
        assert!(labels("unknown").is_empty());
    }

    #[test]
    fn a_transcript_is_read_again_only_after_it_changes() {
        let mut fixture = Fixture::new();
        let transcript = fixture.claude("slug", "one", &[json!({"cwd": "Q:/first"})]);
        let stamp = fs::metadata(&transcript).unwrap().modified().unwrap();
        let report = report(&[row("claude", "one", Some("slug"), 1)], &[("slug", None)]);
        let label = |fixture: &mut Fixture| {
            let folders = fixture.read(&report);
            let project = folders.of(Some("slug"), Tool::Claude, Some("one"));
            project.unwrap().label.clone()
        };
        assert_eq!(label(&mut fixture), "first");
        fixture.claude("slug", "one", &[json!({"cwd": "Q:/other"})]);
        let file = File::options().write(true).open(&transcript).unwrap();
        file.set_modified(stamp).unwrap();
        assert_eq!(label(&mut fixture), "first");
        file.set_modified(stamp + std::time::Duration::from_secs(2))
            .unwrap();
        assert_eq!(label(&mut fixture), "other");
        drop(file);
        fs::remove_file(&transcript).unwrap();
        assert_eq!(label(&mut fixture), "other");
    }
}
