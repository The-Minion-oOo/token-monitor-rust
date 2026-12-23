//! Every AI tool with limits in Javis's order, and the saved choice of which
//! ones are read and which comes first.

use super::codex_limits::Limits;
use super::limit_checks::{Checks, Origin, Wanted};
use super::limit_credentials::Credentials;
use super::limit_settings;
use super::profile_json::{self, Stored};
use super::tool_limits;
use crate::usage::{Config, Tool};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;

const FILE_LIMIT: u64 = 8 * 1024;
pub(super) const CLAUDE: &str = "claude";
pub(super) const CODEX: &str = "codex";

pub(super) struct Entry {
    pub(super) id: &'static str,
    /// The name beside a reading.
    #[allow(dead_code)] // For the single Limits page.
    pub(super) label: &'static str,
    /// The name in Settings.
    pub(super) settings_label: &'static str,
    /// The Vendor Colors row.
    pub(super) color: &'static str,
    /// The checks on the Tool quotas page. Codex and Claude Code have pages of their own.
    pub(super) adapters: &'static [&'static str],
    /// The first adapter reads a signed-in CLI, so it can run without a pasted credential.
    background: bool,
}

const fn entry(id: &'static str, label: &'static str, adapters: &'static [&'static str]) -> Entry {
    Entry {
        id,
        label,
        settings_label: label,
        color: id,
        adapters,
        background: false,
    }
}

const fn cli(id: &'static str, label: &'static str, adapters: &'static [&'static str]) -> Entry {
    Entry {
        background: true,
        ..entry(id, label, adapters)
    }
}

pub(super) const CATALOG: [Entry; 35] = [
    Entry {
        settings_label: "Claude Code",
        ..entry(CLAUDE, "Claude", &[])
    },
    entry(CODEX, "Codex", &[]),
    entry("opencode", "OpenCode", &["opencode", "opencode-console"]),
    entry("cursor", "Cursor", &["cursor"]),
    cli("antigravity", "Antigravity", &["antigravity"]),
    entry("cline", "Cline", &["cline"]),
    Entry {
        color: "droid",
        ..entry("factory", "Factory Droid", &["factory"])
    },
    entry("kimi", "Kimi", &["kimi"]),
    entry("grok", "Grok", &["grok"]),
    entry("copilot", "GitHub Copilot", &["copilot"]),
    entry("zed", "Zed", &["zed"]),
    entry("commandcode", "Command Code", &["commandcode"]),
    entry(
        "mimo",
        "Xiaomi MiMo",
        &["mimo", "mimo-plan-cn", "mimo-console"],
    ),
    cli("muse", "Muse", &["muse"]),
    Entry {
        settings_label: "Z.ai / GLM",
        ..entry("zai", "GLM", &["zai", "zai-cn"])
    },
    entry("zaiteam", "GLM Team", &["zaiteam"]),
    entry("kiro", "Kiro", &["kiro"]),
    entry(
        "workbuddy",
        "WorkBuddy",
        &["workbuddy", "workbuddy-international"],
    ),
    entry("qoder", "Qoder", &["qoder"]),
    entry("deepseek", "DeepSeek", &["deepseek"]),
    entry("devin", "Devin", &["devin"]),
    entry(
        "minimax",
        "Minimax",
        &[
            "minimax",
            "minimax-cn",
            "minimax-balance",
            "minimax-balance-cn",
        ],
    ),
    entry("mistral", "Mistral", &["mistral"]),
    entry("typesafe", "TypeSafe", &["typesafe"]),
    entry(
        "openrouter",
        "OpenRouter",
        &["openrouter", "openrouter-credits"],
    ),
    cli("volcengine", "Volcengine", &["volcengine"]),
    entry("ollama", "Ollama", &["ollama", "ollama-web"]),
    entry("trae", "Trae CN", &["trae", "trae-web"]),
    cli(
        "alibaba",
        "Alibaba Cloud",
        &[
            "alibaba-token",
            "alibaba-token-cn",
            "alibaba-token-international",
            "alibaba-coding",
            "alibaba-team",
        ],
    ),
    entry("stepfun", "StepFun", &["stepfun"]),
    entry("notion", "Notion AI", &["notion"]),
    entry("manus", "Manus", &["manus"]),
    entry("hark", "Hark", &["hark"]),
    entry("opendesign", "OpenDesign", &["opendesign"]),
    entry(
        "thirdparty",
        "Third-party APIs",
        &["newapi-account", "newapi-key", "sub2api", "custom-balance"],
    ),
];

/// The tool with this id, or the one this check belongs to.
pub(super) fn find(id: &str) -> Option<&'static Entry> {
    CATALOG
        .iter()
        .find(|entry| entry.id == id || entry.adapters.contains(&id))
}

/// Names from a newer version are kept in the file and otherwise ignored.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
struct Saved {
    enabled: Vec<String>,
    /// The tools the user or an earlier version placed. The rest follow in catalogue order.
    order: Vec<String>,
    /// Ask Codex for its limits while its page is closed. An older profile only has
    /// the readings from its local sessions then.
    codex_in_background: bool,
}

impl Saved {
    fn new(enabled: &[&str], order: &[&str]) -> Self {
        let owned = |ids: &[&str]| ids.iter().map(|id| (*id).into()).collect();
        Self {
            enabled: owned(enabled),
            order: owned(order),
            codex_in_background: false,
        }
    }

    fn move_first(&mut self, id: &str) {
        self.order.retain(|placed| placed != id);
        self.order.insert(0, id.into());
    }
}

fn load(path: &Path) -> io::Result<Saved> {
    profile_json::read_limited(path, FILE_LIMIT)
}

pub(super) struct Providers {
    saved: Stored<Saved>,
}

impl Providers {
    /// Opens the list for a start of the app, with the two switches of the settings page
    /// set to it. `found` has the tools a new profile begins with.
    pub(super) fn start(
        state_root: &Path,
        settings: &mut limit_settings::Settings,
        claude_first: bool,
        found: Option<Vec<&str>>,
    ) -> Self {
        let mut providers = Self::open(state_root, settings.saved(), claude_first);
        let message = match found {
            Some(found) => providers.seed(&found).err(),
            None => providers.saved.message,
        };
        let on = [CODEX, CLAUDE].map(|id| providers.enabled(id));
        match message {
            Some(message) => settings.revert(on[0], on[1], message),
            None => settings.set_enabled(on[0], on[1]),
        }
        providers
    }

    /// Saves the two switches of the settings page. When that fails they go back to what
    /// is saved, so a tool never looks off while the next start would check it.
    pub(super) fn follow(&mut self, settings: &mut limit_settings::Settings) {
        let saved = settings.saved();
        let mut switches = [(CODEX, saved.codex), (CLAUDE, saved.claude)].into_iter();
        if let Err(message) = switches.try_for_each(|(id, on)| self.set_enabled(id, on)) {
            settings.revert(self.enabled(CODEX), self.enabled(CLAUDE), message);
        }
    }

    /// Without a saved file the choices come from the older settings: the two
    /// switches in `limits` and the tool the Dashboard puts first.
    pub(super) fn open(
        state_root: &Path,
        limits: limit_settings::Saved,
        claude_first: bool,
    ) -> Self {
        let switches = [(CODEX, limits.codex), (CLAUDE, limits.claude)];
        let enabled: Vec<_> = switches
            .into_iter()
            .filter_map(|(id, on)| on.then_some(id))
            .collect();
        let mut older = Saved::new(&enabled, &[CODEX, CLAUDE]);
        if claude_first {
            older.move_first(CLAUDE);
        }
        let mut saved = Stored::open(state_root.join("limit-providers.json"), |path| {
            match load(path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(older.clone()),
                result => result,
            }
        });
        if saved.message.is_some() {
            saved.value = older;
        }
        Self { saved }
    }

    /// Starts a new profile with the tools found on this computer, or Codex without any.
    fn seed(&mut self, found: &[&str]) -> Result<(), &'static str> {
        let found = if found.is_empty() {
            &[CODEX][..]
        } else {
            found
        };
        let seeded = Saved {
            codex_in_background: true,
            ..Saved::new(found, &[])
        };
        self.change(seeded)
    }

    pub(super) fn enabled(&self, id: &str) -> bool {
        self.saved.value.enabled.iter().any(|enabled| enabled == id)
    }

    /// The enabled tools in the saved order.
    pub(super) fn shown(&self) -> Vec<&'static Entry> {
        let mut shown: Vec<_> = CATALOG
            .iter()
            .filter(|entry| self.enabled(entry.id))
            .collect();
        shown.sort_by_key(|entry| self.rank(entry.id));
        shown
    }

    /// Where a tool comes: its place in the saved order, then in the catalogue.
    pub(super) fn rank(&self, id: &str) -> [Option<usize>; 2] {
        let order = &self.saved.value.order;
        let placed = order.iter().position(|placed| placed == id);
        let listed = CATALOG.iter().position(|entry| entry.id == id);
        [placed.or(Some(order.len())), listed]
    }

    /// The checks the background makes for the enabled tools: one for each saved account,
    /// or the sign-in on this computer without any. Nothing is opened or read here.
    pub(super) fn background(&self, credentials: &Credentials) -> Vec<Wanted> {
        let mut checks = Vec::new();
        for entry in CATALOG.iter().filter(|entry| self.enabled(entry.id)) {
            let wanted = |check, origin| Wanted {
                tool: entry.id,
                check,
                origin,
            };
            let before = checks.len();
            for &check in entry.adapters {
                let saved = credentials.accounts(check).cloned();
                checks.extend(saved.map(|record| wanted(check, Origin::Saved(record))));
            }
            if checks.len() > before {
                continue;
            }
            if entry.background {
                checks.push(wanted(entry.adapters[0], Origin::Cli));
                continue;
            }
            let local = entry.adapters.iter().copied();
            let local = local.filter(|check| tool_limits::reads_a_sign_in(check));
            checks.extend(local.map(|check| wanted(check, Origin::SignIn)));
        }
        checks
    }

    pub(super) fn codex_in_background(&self) -> bool {
        self.saved.value.codex_in_background && self.enabled(CODEX)
    }

    /// The background checks and the two limits pages follow the list. Without `background`
    /// nothing is checked.
    pub(super) fn configure(
        &self,
        background: bool,
        saved: limit_settings::Saved,
        credentials: &Credentials,
        checks: &mut Checks,
        [codex, claude]: [&mut Limits; 2],
    ) {
        let wanted = if background {
            self.background(credentials)
        } else {
            Vec::new()
        };
        checks.configure(wanted, saved);
        codex.configure(saved, background && self.codex_in_background());
        claude.configure(saved, false);
    }

    fn change(&mut self, next: Saved) -> Result<(), &'static str> {
        self.saved.save(next.clone(), load);
        // A file that can be read again takes the place of the edit.
        if self.saved.value == next {
            return Ok(());
        }
        let message = self.saved.message;
        Err(message.unwrap_or("Could not save the settings."))
    }

    pub(super) fn set_enabled(&mut self, id: &str, on: bool) -> Result<(), &'static str> {
        let mut next = self.saved.value.clone();
        next.enabled.retain(|enabled| enabled != id);
        if on {
            next.enabled.push(id.into());
        }
        if on == self.enabled(id) {
            return Ok(());
        }
        self.change(next)
    }

    pub(super) fn move_first(&mut self, id: &str) -> Result<(), &'static str> {
        let mut next = self.saved.value.clone();
        next.move_first(id);
        self.change(next)
    }
}

/// The tools with usage here whose limits need no pasted credential. This looks at
/// folders and files and starts nothing.
pub(super) fn found(config: &Config) -> Vec<&'static str> {
    let roots = config.default_roots();
    let used = |tool| {
        roots
            .iter()
            .any(|(root, path)| *root == tool && path.is_dir())
    };
    CATALOG
        .iter()
        .map(|entry| entry.id)
        .filter(|&id| match id {
            CLAUDE => used(Tool::Claude),
            CODEX => used(Tool::Codex),
            _ => tool_limits::installed(id),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(codex: bool, claude: bool) -> limit_settings::Saved {
        let saved = serde_json::json!({"codex": codex, "claude": claude});
        serde_json::from_value(saved).unwrap()
    }

    /// The enabled checks as `check` for a CLI, `check?` for a sign-in on this computer
    /// and `check#slot` for a saved account.
    fn checks(providers: &Providers, credentials: &Credentials) -> Vec<String> {
        let checks = providers.background(credentials).into_iter();
        let name = |wanted: Wanted| match wanted.origin {
            Origin::Cli => wanted.check.into(),
            Origin::SignIn => format!("{}?", wanted.check),
            Origin::Saved(record) => format!("{}#{}", wanted.check, record.id),
        };
        checks.map(name).collect()
    }

    fn shown(providers: &Providers) -> Vec<&'static str> {
        providers.shown().iter().map(|entry| entry.id).collect()
    }

    #[test]
    fn the_catalogue_keeps_the_desktop_order_and_covers_every_check() {
        let ids: Vec<_> = CATALOG.iter().map(|entry| entry.id).collect();
        assert_eq!(
            ids.join(" "),
            "claude codex opencode cursor antigravity cline factory kimi grok copilot zed \
             commandcode mimo muse zai zaiteam kiro workbuddy qoder deepseek devin minimax \
             mistral typesafe openrouter volcengine ollama trae alibaba stepfun notion manus \
             hark opendesign thirdparty"
        );
        let labels: Vec<_> = ["claude", "zai", "factory", "minimax"]
            .into_iter()
            .map(|id| find(id).unwrap())
            .map(|entry| (entry.label, entry.settings_label, entry.color))
            .collect();
        assert_eq!(
            labels,
            [
                ("Claude", "Claude Code", "claude"),
                ("GLM", "Z.ai / GLM", "zai"),
                ("Factory Droid", "Factory Droid", "droid"),
                ("Minimax", "Minimax", "minimax"),
            ]
        );
        let mut adapters: Vec<_> = CATALOG.iter().flat_map(|entry| entry.adapters).collect();
        let mut checks = tool_limits::ids();
        adapters.sort();
        checks.sort();
        assert_eq!(adapters, checks.iter().collect::<Vec<_>>());
        for entry in &CATALOG {
            let local = entry
                .adapters
                .first()
                .is_some_and(|id| tool_limits::reads_a_cli(id));
            assert_eq!(entry.background, local, "{}", entry.id);
        }
    }

    #[test]
    fn an_older_profile_keeps_its_choices_and_checks_nothing_new() {
        for (settings, claude_first, expected) in [
            (limits(true, true), false, &["codex", "claude"][..]),
            (limits(true, true), true, &["claude", "codex"]),
            (limits(false, true), false, &["claude"]),
            (limits(false, false), true, &[]),
        ] {
            let root = tempfile::tempdir().unwrap();
            let providers = Providers::open(root.path(), settings, claude_first);
            assert_eq!(shown(&providers), expected);
            let credentials = Credentials::open(root.path());
            assert!(providers.background(&credentials).is_empty());
            assert!(!providers.codex_in_background());
            // Reading the older settings writes nothing.
            assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
        }
    }

    #[test]
    fn a_new_profile_starts_with_what_was_found_or_codex() {
        for (found, expected) in [
            (
                &["claude", "codex", "muse"][..],
                &["claude", "codex", "muse"][..],
            ),
            (&["claude"], &["claude"]),
            (&[], &["codex"]),
        ] {
            let root = tempfile::tempdir().unwrap();
            let open = || Providers::open(root.path(), Default::default(), false);
            open().seed(found).unwrap();
            // The next start finds the same choice and is no longer new.
            let providers = open();
            assert_eq!(shown(&providers), expected);
            assert_eq!(providers.codex_in_background(), expected.contains(&"codex"));
            let checked = if found.contains(&"muse") {
                &["muse"][..]
            } else {
                &[]
            };
            let credentials = Credentials::open(root.path());
            assert_eq!(checks(&providers, &credentials), checked);
        }
    }

    #[test]
    fn saved_choices_win_over_the_older_settings_and_keep_newer_names() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("limit-providers.json");
        let open = || Providers::open(root.path(), limits(true, true), true);
        std::fs::write(
            &path,
            r#"{"enabled":["muse","later","claude","codex","claude"],"order":["later","muse"]}"#,
        )
        .unwrap();
        let mut providers = open();
        assert_eq!(shown(&providers), ["muse", "claude", "codex"]);
        let credentials = Credentials::open(root.path());
        assert_eq!(checks(&providers, &credentials), ["muse"]);
        providers.set_enabled(CLAUDE, false).unwrap();
        providers.move_first(CODEX).unwrap();
        assert_eq!(shown(&open()), ["codex", "muse"]);
        let saved = load(&path).unwrap();
        assert_eq!(saved.enabled, ["muse", "later", "codex"]);
        assert_eq!(saved.order, ["codex", "later", "muse"]);
        // Turning it back on doesn't start a Codex check in the background.
        providers.set_enabled(CODEX, false).unwrap();
        providers.set_enabled(CODEX, true).unwrap();
        assert!(!providers.codex_in_background());
    }

    #[test]
    fn saved_accounts_and_local_sign_ins_are_used_only_for_an_enabled_tool() {
        let root = tempfile::tempdir().unwrap();
        let mut credentials = Credentials::open(root.path());
        let key = |key: &str| tool_limits::Credential::new(key.into(), String::new());
        for (check, text) in [
            ("deepseek", "fixture-a"),
            ("deepseek", "fixture-b"),
            ("zai-cn", "fixture-c"),
        ] {
            credentials.save(None, check, &key(text)).unwrap();
        }
        let mut providers = Providers::open(root.path(), limits(true, true), false);
        assert!(checks(&providers, &credentials).is_empty());
        for id in ["deepseek", "zai", "minimax", "qoder", "muse"] {
            providers.set_enabled(id, true).unwrap();
        }
        // Qoder keeps its sign-in in a browser, so there is nothing to read.
        let expected = [
            "muse",
            "zai-cn#3",
            "deepseek#1",
            "deepseek#2",
            "minimax?",
            "minimax-cn?",
        ];
        assert_eq!(checks(&providers, &credentials), expected);
        providers.set_enabled("deepseek", false).unwrap();
        credentials.remove(3).unwrap();
        let expected = ["muse", "zai?", "zai-cn?", "minimax?", "minimax-cn?"];
        assert_eq!(checks(&providers, &credentials), expected);
    }

    #[test]
    fn an_unreadable_file_falls_back_to_the_older_settings() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("limit-providers.json");
        std::fs::write(&path, "{").unwrap();
        let mut providers = Providers::open(root.path(), limits(false, true), false);
        assert_eq!(shown(&providers), ["claude"]);
        assert_eq!(std::fs::read(&path).unwrap(), b"{");
        providers.set_enabled(CODEX, true).unwrap();
        assert_eq!(shown(&providers), ["codex", "claude"]);
        let kept = root.path().join("limit-providers.unreadable-1.json");
        assert_eq!(std::fs::read(kept).unwrap(), b"{");
    }

    #[test]
    fn local_folders_decide_whether_codex_and_claude_were_found() {
        let root = tempfile::tempdir().unwrap();
        let config = crate::windows::support_report::tests::config(root.path());
        let local = |config: &Config| {
            let mut found = found(config);
            found.retain(|id| [CLAUDE, CODEX].contains(id));
            found
        };
        assert!(local(&config).is_empty());
        std::fs::create_dir_all(config.claude_home.join("projects")).unwrap();
        assert_eq!(local(&config), ["claude"]);
        std::fs::create_dir_all(config.codex_home.join("sessions")).unwrap();
        assert_eq!(local(&config), ["claude", "codex"]);
    }
}
