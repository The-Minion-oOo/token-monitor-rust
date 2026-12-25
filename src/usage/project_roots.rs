//! Finds the project a folder belongs to, so every folder name a tool records for it is one project.

use super::wsl::{RunningDistributions, distribution_name};
use super::{Config, Report, Tool, agent_sources::AgentRoots, session_source_roots};
use crate::history::PROJECT_ROOTS_FILE;
use crate::profile_json;
use crate::transcripts::{SessionSource, Sources, TitleCache};
use std::collections::BTreeMap;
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
    links: Vec<(String, String)>,
    /// Until the file has been read, its links could still be lost by writing.
    loaded: bool,
    unsaved: bool,
    projects: BTreeMap<String, Arc<Project>>,
}

impl ProjectRoots {
    pub(super) fn new(config: &Config) -> Self {
        Self {
            file: config.state_root().join(PROJECT_ROOTS_FILE),
            ..Self::default()
        }
    }

    /// A damaged file is kept beside its replacement. After any other error the file stays as it
    /// is, and the next scan tries again.
    fn load(&mut self) {
        if !self.loaded
            && let Ok(saved) = profile_json::recover(&self.file, profile_json::read)
        {
            self.loaded = true;
            let found = std::mem::replace(&mut self.links, saved.unwrap_or_default());
            for (key, root) in found {
                self.remember(key, root);
            }
        }
    }

    fn remember(&mut self, key: String, root: String) {
        let link = (key, root);
        if !self.links.contains(&link) {
            self.links.retain(|(key, _)| *key != link.0);
            self.links.push(link);
            let extra = self.links.len().saturating_sub(MAX_REMEMBERED);
            self.links.drain(..extra);
            self.unsaved = true;
        }
    }

    /// A failed write is tried again after the next scan.
    fn save(&mut self) {
        if self.unsaved && self.loaded {
            self.unsaved = profile_json::write(&self.file, &self.links).is_err();
        }
    }

    fn project(&mut self, path: &str, running: &RunningDistributions) -> Option<Arc<Project>> {
        let (mut path, mut key) = spell(path)?;
        let folder = Path::new(&path);
        let moved = match repository(folder, |dir| running.holds(dir)) {
            Some(root) if root == folder => None,
            Some(root) => {
                let root = root.to_str()?.to_owned();
                self.remember(key.clone(), root.clone());
                Some(root)
            }
            None => self
                .links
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

/// The folder with one spelling, and the same folder as a key. Case matters only in Linux folders.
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
        let key = if let Some(name) = distribution_name(Path::new(path)) {
            let folder = path.splitn(5, '/').nth(4).unwrap_or_default();
            format!("//wsl.localhost/{}/{folder}", name.to_lowercase())
        } else if windows {
            path.to_lowercase()
        } else {
            path.to_owned()
        };
        (path.to_owned(), key)
    })
}

/// The repository a linked worktree came from, or the folder itself. None if the files cannot say.
/// `holds` tells which folders can be opened, since a worktree can point anywhere.
fn repository(folder: &Path, holds: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    if !holds(folder) {
        return None;
    }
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
    let git = std::path::absolute(folder.join(link)).ok()?;
    if !holds(&git) {
        return None;
    }
    // A submodule has no such file and stays its own project.
    let common = read_link(&git.join("commondir"))?;
    let common = std::path::absolute(git.join(common.trim())).ok()?;
    // The project is the folder around `.git`, or around a bare repository such as `.bare`.
    if common.file_name()?.to_str()?.starts_with('.') {
        return common.parent().map(Path::to_owned);
    }
    Some(common)
}

fn read_link(path: &Path) -> Option<String> {
    if !fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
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
    cowork: BTreeMap<String, Selected>,
}

/// The project that was chosen for a Cowork session, and the folder that Claude worked in.
struct Selected {
    project: Arc<Project>,
    output: Option<Arc<Project>>,
}

impl Selected {
    /// The chosen project stands in for that folder, and never for another one.
    fn over<'a>(&'a self, found: Option<&'a Arc<Project>>) -> &'a Arc<Project> {
        let worked = |found: &&Arc<Project>| {
            let output = self.output.as_ref();
            !output.is_some_and(|output| Arc::ptr_eq(output, found))
        };
        found.filter(worked).unwrap_or(&self.project)
    }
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
        roots.load();
        let projects = Self::find(report, config, agents, titles, roots, cancelled);
        roots.save();
        projects
    }

    fn find(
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
        let mut unknown = Sources::new();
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
                unknown.insert(key, SessionSource::default());
            }
        }
        let claude = report.entries.iter().any(|row| row.client == Tool::Claude);
        let found = Self::of_sessions(unknown, config, agents, titles, roots, &running, cancelled);
        projects.sessions.extend(found);
        if claude {
            projects.cowork = Self::selected(config, titles, roots, &running, cancelled);
        }
        projects
    }

    fn selected(
        config: &Config,
        titles: &mut TitleCache,
        roots: &mut ProjectRoots,
        running: &RunningDistributions,
        cancelled: &impl Fn() -> bool,
    ) -> BTreeMap<String, Selected> {
        let usual = config.scanner_home.join(".claude/cowork/outputs");
        titles
            .cowork(config, cancelled)
            .filter_map(|(id, cowork)| {
                let output = cowork.output.as_deref().or(usual.to_str())?;
                let output = roots.project(output, running);
                let mut selected = cowork.selected.iter();
                let project = selected.find_map(|folder| {
                    let project = roots.project(folder, running)?;
                    let own = output
                        .as_ref()
                        .is_some_and(|own| Arc::ptr_eq(own, &project));
                    (!own).then_some(project)
                })?;
                Some((id.to_owned(), Selected { project, output }))
            })
            .collect()
    }

    /// The projects of sessions, from the folders their transcripts recorded.
    pub(super) fn of_sessions(
        sessions: Sources,
        config: &Config,
        agents: &AgentRoots,
        titles: &mut TitleCache,
        roots: &mut ProjectRoots,
        running: &RunningDistributions,
        cancelled: &impl Fn() -> bool,
    ) -> BTreeMap<(Tool, String), Arc<Project>> {
        roots.load();
        let claude: Vec<_> = sessions
            .keys()
            .filter(|(tool, _)| *tool == Tool::Claude)
            .map(|(_, id)| id.clone())
            .collect();
        let folders = titles.working_folders(
            config,
            sessions,
            || session_source_roots(config, agents, cancelled),
            running,
            cancelled,
        );
        let mut found: BTreeMap<_, _> = folders
            .into_iter()
            .filter_map(|(key, folder)| Some((key, roots.project(&folder, running)?)))
            .collect();
        if !claude.is_empty() {
            let cowork = Self::selected(config, titles, roots, running, cancelled);
            for id in claude {
                if let Some(selected) = cowork.get(&id) {
                    let key = (Tool::Claude, id);
                    let project = Arc::clone(selected.over(found.get(&key)));
                    found.insert(key, project);
                }
            }
        }
        roots.save();
        found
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
        let found = self
            .workspace(workspace)
            .or_else(|| self.sessions.get(&(tool, session?.to_owned())));
        let cowork = session.filter(|_| tool == Tool::Claude);
        match cowork.and_then(|id| self.cowork.get(id)) {
            Some(selected) => Some(selected.over(found)),
            None => found,
        }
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
            // Git answers with the full name of a folder, and TEMP can hold a short one.
            let temp = std::env::temp_dir().canonicalize().unwrap();
            let temp = temp.to_str().unwrap().trim_start_matches(r"\\?\");
            let dir = tempfile::tempdir_in(temp).unwrap();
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
            self.roots.load();
            let project = self.roots.project(path, &RunningDistributions::default());
            self.roots.save();
            project.unwrap()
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

    /// A commit in a repository without files of its own.
    fn git_tree(folder: &str, message: &str) -> String {
        let tree = git(folder, &["hash-object", "-t", "tree", "-w", "--stdin"]);
        git(folder, &["commit-tree", &tree, "-m", message])
    }

    fn git(folder: &str, arguments: &[&str]) -> String {
        let output = Command::new("git")
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(["-C", folder])
            .args(arguments)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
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
            ("/home/me/app/", "/home/me/app", "app"),
            ("/", " / ", "/"),
        ] {
            let project = fixture.project(path);
            assert_eq!(project.label, label);
            assert!(Arc::ptr_eq(&project, &fixture.project(same)), "{same}");
        }
        let lower = fixture.project("/home/me/app");
        assert!(!Arc::ptr_eq(&lower, &fixture.project("/home/me/App")));
        for (path, same) in [
            (r"\\server\share\Tools", "//SERVER/share/tools/"),
            (
                r"\\wsl$\Ubuntu\home\me\App",
                "//wsl.localhost/ubuntu/home/me/App",
            ),
        ] {
            assert_eq!(spell(path).unwrap().1, spell(same).unwrap().1);
        }
        let linux = "//wsl.localhost/Ubuntu/home/me/";
        let (app, other) = (format!("{linux}App"), format!("{linux}app"));
        assert_ne!(spell(&app).unwrap().1, spell(&other).unwrap().1);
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
        let other = if cfg!(windows) {
            linked.replace('\\', "/").to_uppercase()
        } else {
            format!("{linked}/")
        };
        assert_eq!(fixture.project(&other).label, "My-Repo");
        fixture.roots = ProjectRoots::default();
        assert_eq!(fixture.project(linked).label, "fix-login");
    }

    #[test]
    fn a_worktree_is_followed_only_into_folders_that_can_be_opened() {
        #[cfg(windows)]
        {
            let running = RunningDistributions::fixture(&["Ubuntu"]);
            assert!(running.holds(Path::new("//wsl.localhost/Ubuntu/home/me/repo/.git")));
            for folder in [
                "//wsl.localhost/Stopped/home/me/repo/.git",
                "//server/share/repo/.git",
                "/home/me/repo/.git",
            ] {
                assert!(!running.holds(Path::new(folder)), "{folder}");
            }
        }

        let mut fixture = Fixture::new();
        let git = PathBuf::from(fixture.folder("repo/.git/worktrees/tree"));
        fs::write(git.join("commondir"), "../..\n").unwrap();
        let tree = PathBuf::from(fixture.folder("tree"));
        fs::write(tree.join(".git"), "gitdir: ../repo/.git/worktrees/tree\n").unwrap();
        let repo = fixture.dir.path().join("repo");
        assert_eq!(repository(&tree, |_| true), Some(repo));
        assert_eq!(repository(&tree, |dir| dir != git), None);
        assert_eq!(repository(&tree, |dir| dir != tree), None);
        assert_eq!(fixture.project(tree.to_str().unwrap()).label, "repo");
    }

    #[test]
    fn a_hidden_bare_repository_is_named_after_its_folder() {
        let mut fixture = Fixture::new();
        let bare = fixture.folder("shop/.bare");
        git(&bare, &["init", "-q", "--bare"]);
        let tree = git_tree(&bare, "start");
        let main = fixture.dir.path().join("shop/main");
        git(
            &bare,
            &["worktree", "add", "-q", main.to_str().unwrap(), &tree],
        );
        let project = fixture.project(main.to_str().unwrap());
        assert_eq!(project.label, "shop");
        let folder = fixture.folder("shop");
        assert_eq!(fixture.project(&folder), project);
    }

    #[test]
    fn saved_links_survive_a_file_that_cannot_be_read() {
        let mut fixture = Fixture::new();
        let file = fixture.roots.file.clone();
        let gone = "q:/trees/old".to_owned();
        profile_json::write(&file, &[(gone.clone(), "Q:/work/Shop".to_owned())]).unwrap();
        let saved = fs::read(&file).unwrap();
        fixture
            .roots
            .remember("q:/trees/new".into(), "Q:/work/App".into());
        let lock = crate::platform::testing::shut(&file);
        assert_eq!(fixture.project(&gone).label, "old");
        drop(lock);
        assert_eq!(fs::read(&file).unwrap(), saved);
        assert_eq!(fixture.project(&gone).label, "Shop");
        let links: Vec<(String, String)> = profile_json::read(&file).unwrap();
        assert_eq!(links.len(), 2);

        fs::write(&file, "{").unwrap();
        fixture.roots = ProjectRoots::new(&fixture.config);
        fixture
            .roots
            .remember("q:/trees/new".into(), "Q:/work/App".into());
        assert_eq!(fixture.project("q:/trees/new").label, "App");
        assert_eq!(
            fs::read(file.with_extension("unreadable-1.json")).unwrap(),
            b"{"
        );
        let links: Vec<(String, String)> = profile_json::read(&file).unwrap();
        assert_eq!(links.len(), 1);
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
    fn a_cowork_session_belongs_to_the_folder_that_was_chosen_for_it() {
        let mut fixture = Fixture::new();
        let store = fixture.config.home.join("AppData/Roaming/Claude");
        let store = store.join("local-agent-mode-sessions/account/org");
        fs::create_dir_all(&store).unwrap();
        for (id, cwd, folders) in [
            (
                "chosen",
                "Q:/run/outputs",
                json!(["Q:/run/outputs", "Q:/harbor"]),
            ),
            ("none", "Q:/run/outputs", json!([])),
            ("usual", "", json!(["Q:/dock"])),
            ("elsewhere", "Q:/run/outputs", json!(["Q:/harbor"])),
        ] {
            let record = json!({"cliSessionId":id,"cwd":cwd,"userSelectedFolders":folders});
            fs::write(store.join(format!("local_{id}.json")), record.to_string()).unwrap();
        }
        let usual = fixture.config.home.join(".claude/cowork/outputs");
        fixture.claude("slug", "usual", &[json!({"cwd": usual})]);
        let report = report(
            &[
                row("claude", "chosen", Some("run"), 1),
                row("claude", "none", Some("run"), 1),
                row("claude", "usual", None, 1),
                row("claude", "elsewhere", Some("shop"), 1),
            ],
            &[("run", Some("Q:/run/outputs")), ("shop", Some("Q:/shop"))],
        );
        let folders = fixture.read(&report);
        for (workspace, id, label) in [
            (Some("run"), "chosen", "harbor"),
            (Some("run"), "none", "outputs"),
            (None, "usual", "dock"),
            (Some("shop"), "elsewhere", "shop"),
        ] {
            let project = folders.of(workspace, Tool::Claude, Some(id));
            assert_eq!(project.unwrap().label, label, "{id}");
        }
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

    #[test]
    fn a_stopped_search_keeps_the_folders_of_known_transcripts() {
        let mut fixture = Fixture::new();
        fixture.claude("slug", "known", &[json!({"cwd": "Q:/first"})]);
        let key = |id: &str| (Tool::Claude, id.to_owned());
        let known = [key("known")].into_iter();
        let mut sources = fixture
            .titles
            .scan_home(&fixture.config, known, &Default::default(), || false)
            .sources;
        let stopped = std::cell::Cell::new(false);
        sources.insert(key("missing"), SessionSource::default());
        let folders = fixture.titles.working_folders(
            &fixture.config,
            sources,
            || {
                stopped.set(true);
                fixture.config.roots()
            },
            &RunningDistributions::default(),
            &|| stopped.get(),
        );
        assert_eq!(folders, [(key("known"), "Q:/first".to_owned())]);
    }

    #[test]
    fn folders_are_searched_again_only_for_a_new_session() {
        let mut fixture = Fixture::new();
        let searches = std::cell::Cell::new(0);
        let mut look = |ids: &[&str]| {
            let sessions = ids.iter().map(|id| {
                let key = (Tool::Claude, (*id).to_owned());
                (key, SessionSource::default())
            });
            let roots = || {
                searches.set(searches.get() + 1);
                fixture.config.roots()
            };
            fixture.titles.working_folders(
                &fixture.config,
                sessions.collect(),
                roots,
                &RunningDistributions::default(),
                &|| false,
            );
            searches.get()
        };
        assert_eq!(look(&["gone"]), 1);
        assert_eq!(look(&["gone"]), 1);
        assert_eq!(look(&["gone", "new"]), 2);
        assert_eq!(look(&["gone", "new"]), 2);
    }
}
