//! Every AI tool with limits in Javis's order, and the saved choice of which
//! ones are read and which comes first.

use super::agy_accounts::Accounts as Agy;
use super::codex_limits::Limits;
use super::limit_checks::{Checks, Origin, Wanted};
use super::limit_credentials::{Credentials, Record};
use super::limit_readings::{SPEND, State, Status, current_name};
use super::limit_settings;
use super::limits_view::{Account, list::Change};
use super::profile_json::{self, Stored};
use super::tool_limits;
use crate::desktop_locale::Language;
use crate::usage::{Config, Tool, tool_sources};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io;
use std::path::Path;

const FILE_LIMIT: u64 = 8 * 1024;
pub(super) const CLAUDE: &str = "claude";
pub(super) const CODEX: &str = "codex";
/// The credits that the plugin OpenAI API Credits adds. As in the desktop app, they stay on this
/// computer and have no history.
pub(super) const OPENAI: &str = "openai";
const CREDITS: &str = "Credits";
const RESETS: &str = "Resets";

#[derive(Debug, Eq, PartialEq)]
pub(super) struct Entry {
    pub(super) id: &'static str,
    /// The name beside a reading.
    pub(super) label: &'static str,
    /// The name in Settings.
    pub(super) settings_label: &'static str,
    /// The Vendor Colors row.
    pub(super) color: &'static str,
    /// What the background can check. Codex and Claude Code have readers of their own.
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

pub(super) const CATALOG: [Entry; 39] = [
    entry(CLAUDE, "Claude", &["claude-web"]),
    entry(CODEX, "Codex", &[]),
    entry(
        "opencode",
        "OpenCode",
        &["opencode", "opencode-console", tool_limits::OPENCODE_LOCAL],
    ),
    entry("hermes", "Hermes", &["hermes"]),
    entry("cursor", "Cursor", &["cursor"]),
    cli("antigravity", "Antigravity", &["antigravity"]),
    entry("cline", "Cline", &["cline"]),
    Entry {
        color: "droid",
        ..entry("factory", "Factory Droid", &["factory"])
    },
    entry("kimi", "Kimi", &["kimi", "kimi-web"]),
    cli("grok", "Grok", &["grok-cli", "grok"]),
    entry("copilot", "GitHub Copilot", &["copilot"]),
    entry("zed", "Zed", &["zed"]),
    entry("commandcode", "Command Code", &["commandcode"]),
    entry(
        "mimo",
        "Xiaomi MiMo",
        &["mimo", "mimo-plan-cn", "mimo-console"],
    ),
    cli("muse", "Muse", &["muse", "muse-web"]),
    Entry {
        settings_label: "Z.ai / GLM",
        ..entry("zai", "GLM", &["zai", "zai-cn"])
    },
    entry("zaiteam", "GLM Team", &["zaiteam"]),
    cli("kiro", "Kiro", &["kiro-cli", "kiro"]),
    entry(
        "workbuddy",
        "WorkBuddy",
        &["workbuddy", "workbuddy-international"],
    ),
    entry("qoder", "Qoder", &["qoder"]),
    entry("deepseek", "DeepSeek", &["deepseek", "deepseek-web"]),
    entry("devin", "Devin", &["devin"]),
    entry(
        "minimax",
        "Minimax",
        &[
            "minimax",
            "minimax-cn",
            "minimax-balance",
            "minimax-balance-cn",
            "minimax-code",
            "minimax-code-cn",
        ],
    ),
    entry("mistral", "Mistral", &["mistral"]),
    entry("gemini", "Gemini", &["gemini"]),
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
    entry("vercel", "Vercel", &["vercel"]),
    entry(
        "thirdparty",
        "Third-party APIs",
        &["newapi-account", "newapi-key", "sub2api", "custom-balance"],
    ),
    Entry {
        color: CODEX,
        ..entry(OPENAI, "OpenAI", &["openai-credits"])
    },
];

/// The checks that use the sign-in of a tool which an older profile could only turn on for a
/// pasted report or a credential. They need a choice of their own there.
const OWN_SIGN_INS: [(&str, &[&str]); 3] = [
    ("kiro", &["kiro-cli"]),
    ("cursor", &["cursor"]),
    ("minimax", &["minimax-code", "minimax-code-cn"]),
];

/// Its messages don't say whose they are, so with several accounts there is no estimate.
fn add_estimate(checks: &mut Vec<Wanted>) {
    let own = |check: &Wanted| check.tool == "opencode";
    if checks.iter().filter(|check| own(check)).count() == 1
        && let Some(place) = checks.iter().position(own)
    {
        let estimate = Wanted {
            check: tool_limits::OPENCODE_LOCAL,
            origin: Origin::Cli,
            ..checks[place].clone()
        };
        checks.insert(place + 1, estimate);
    }
}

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
    /// Ask Codex for its limits while the Limits page is closed. An older profile only has
    /// the readings from its local sessions then, until Codex is turned on again.
    codex_in_background: bool,
    /// Ask Claude Code for its limits with its own command. An older profile only has the
    /// readings of its status line, until this or Claude is turned on.
    claude_command: bool,
    /// The tools of `OWN_SIGN_INS` that may be asked. Turning one on adds it.
    own_sign_ins: Vec<String>,
    /// Home's own order and what it leaves out. Without an order the lowest comes first.
    home_order: Vec<String>,
    home_hidden: Vec<String>,
    /// The Dashboard's own order. Without one the lowest comes first.
    dashboard_order: Vec<String>,
    /// The usage items that are left out everywhere, as `provider/item`.
    hidden_items: Vec<String>,
    /// The saved accounts that aren't checked for now.
    paused: Vec<u64>,
    /// The accounts of this computer the user placed. The others follow.
    account_order: Vec<u64>,
    /// A saved key of OpenCode and a console session that the user said are the same account.
    joined: Vec<[u64; 2]>,
}

/// Which list an order belongs to.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum Place {
    Limits,
    Home,
    Dashboard,
}

impl Saved {
    fn new(enabled: &[&str], order: &[&str]) -> Self {
        let owned = |ids: &[&str]| ids.iter().map(|id| (*id).into()).collect();
        Self {
            enabled: owned(enabled),
            order: owned(order),
            ..Self::default()
        }
    }

    fn placed(&self, place: Place) -> &Vec<String> {
        match place {
            Place::Limits => &self.order,
            Place::Home => &self.home_order,
            Place::Dashboard => &self.dashboard_order,
        }
    }

    fn placed_mut(&mut self, place: Place) -> &mut Vec<String> {
        match place {
            Place::Limits => &mut self.order,
            Place::Home => &mut self.home_order,
            Place::Dashboard => &mut self.dashboard_order,
        }
    }
}

fn load(path: &Path) -> io::Result<Saved> {
    profile_json::read_limited(path, FILE_LIMIT)
}

pub(super) struct Providers {
    saved: Stored<Saved>,
    /// Whether the plugin with the OpenAI credits runs, and then whether it only shows the balance.
    credits: Option<bool>,
    /// The hidden usage items that were reported the last time.
    left_out: BTreeSet<String>,
    /// How the console sessions are that show as part of another account.
    joined: Vec<(u64, Status)>,
}

/// A usage item of a provider in its settings.
pub(super) struct Item {
    pub(super) name: String,
    pub(super) shown: bool,
    /// Whether the provider reports it now. A hidden one is listed without that too.
    pub(super) reported: bool,
}

impl Providers {
    /// Opens the list for a start of the app. `found` has the tools a new profile begins
    /// with, and `preferred` is the one an older Dashboard put first.
    pub(super) fn start(
        state_root: &Path,
        limits: limit_settings::Saved,
        preferred: Option<&str>,
        found: Option<Vec<&str>>,
    ) -> Self {
        let mut providers = Self::open(state_root, limits, preferred);
        if let Some(found) = found {
            let _ = providers.seed(&found);
        }
        providers
    }

    /// Without a saved file the choices come from the older settings: the two
    /// switches in `limits` and the tool the Dashboard puts first.
    pub(super) fn open(
        state_root: &Path,
        limits: limit_settings::Saved,
        preferred: Option<&str>,
    ) -> Self {
        let switches = [(CODEX, limits.codex), (CLAUDE, limits.claude)];
        let enabled: Vec<_> = switches
            .into_iter()
            .filter_map(|(id, on)| on.then_some(id))
            .collect();
        let mut older = Saved::new(&enabled, &[]);
        older.dashboard_order.extend(preferred.map(Into::into));
        let mut saved = Stored::open(state_root.join("limit-providers.json"), |path| {
            match load(path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(older.clone()),
                result => result,
            }
        });
        if saved.message.is_some() {
            saved.value = older;
        }
        for name in &mut saved.value.hidden_items {
            if let Some((id, item)) = name.split_once('/')
                && let Some(current) = current_name(id, item)
            {
                *name = format!("{id}/{current}");
            }
        }
        Self {
            saved,
            credits: None,
            left_out: BTreeSet::new(),
            joined: Vec::new(),
        }
    }

    /// Returns whether this changed anything.
    #[cfg(any(desktop, test))]
    pub(super) fn set_credits(&mut self, credits: Option<bool>) -> bool {
        std::mem::replace(&mut self.credits, credits) != credits
    }

    /// Deletes the session for the OpenAI credits and turns them off.
    #[cfg(any(desktop, test))]
    pub(super) fn forget_openai(
        &mut self,
        credentials: &mut Credentials,
    ) -> Result<(), &'static str> {
        let entry = find(OPENAI).expect("a known tool");
        let saved: Vec<_> = accounts(entry, credentials).map(|own| own.id).collect();
        saved
            .into_iter()
            .try_for_each(|id| credentials.remove(id))?;
        let mut next = self.saved.value.clone();
        next.enabled.retain(|enabled| enabled != OPENAI);
        self.change(next)
    }

    /// Whether a tool can be turned on. A plugin has to add the OpenAI credits first.
    pub(super) fn offers(&self, id: &str) -> bool {
        id != OPENAI || self.credits.is_some()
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
            claude_command: true,
            ..Saved::new(found, &[])
        };
        self.change(seeded)
    }

    pub(super) fn enabled(&self, id: &str) -> bool {
        self.offers(id) && self.saved.value.enabled.iter().any(|enabled| enabled == id)
    }

    /// The enabled tools in the order of the Limits page.
    pub(super) fn shown(&self) -> Vec<&'static Entry> {
        self.shown_in(Place::Limits)
    }

    /// The enabled tools in the order of one list. Those without a place of their own
    /// follow in the order of the Limits page.
    pub(super) fn shown_in(&self, place: Place) -> Vec<&'static Entry> {
        let enabled = CATALOG.iter().filter(|entry| self.enabled(entry.id));
        let mut shown: Vec<_> = enabled.collect();
        for place in [Place::Limits, place] {
            let order = self.saved.value.placed(place);
            shown.sort_by_key(|entry| {
                let placed = order.iter().position(|placed| placed == entry.id);
                placed.unwrap_or(order.len())
            });
        }
        shown
    }

    /// Whether a list has an order of its own.
    pub(super) fn is_ordered(&self, place: Place) -> bool {
        !self.saved.value.placed(place).is_empty()
    }

    pub(super) fn on_home(&self, id: &str) -> bool {
        !self
            .saved
            .value
            .home_hidden
            .iter()
            .any(|hidden| hidden == id)
    }

    fn hides(&self, id: &str, item: &str) -> bool {
        let hidden = &self.saved.value.hidden_items;
        hidden.iter().any(|hidden| {
            let hidden = hidden.split_once('/');
            hidden == Some((id, item))
        })
    }

    /// Makes one account of each pair the user joined.
    pub(super) fn join(&mut self, states: &mut Vec<State>, now: DateTime<Utc>) {
        self.joined.clear();
        for &[key, session] in &self.saved.value.joined {
            if key == session {
                continue;
            }
            let place = |slot, adapter| {
                states
                    .iter()
                    .position(|own| own.account == Some(slot) && own.provider.id() == adapter)
            };
            let (Some(key), Some(session)) =
                (place(key, "opencode"), place(session, "opencode-console"))
            else {
                continue;
            };
            let key = key - usize::from(session < key);
            let session = states.remove(session);
            self.joined
                .extend(session.account.map(|slot| (slot, session.status)));
            states[key].join(session, now);
        }
    }

    /// The status of a console session that shows as part of another account.
    pub(super) fn joined_status(&self, slot: u64) -> Option<Status> {
        let mut joined = self.joined.iter();
        joined.find(|own| own.0 == slot).map(|own| own.1)
    }

    /// The other half of a joined account.
    pub(super) fn joined_with(&self, slot: u64) -> Option<u64> {
        let pair = self
            .saved
            .value
            .joined
            .iter()
            .find(|own| own.contains(&slot));
        pair?.iter().copied().find(|own| *own != slot)
    }

    #[cfg(any(desktop, test))]
    pub(super) fn prune_joins(&mut self, credentials: &Credentials) -> Result<(), &'static str> {
        if self.saved.value.joined.is_empty() || credentials.ids().is_none() {
            return Ok(());
        }
        let has = |check, slot| credentials.accounts(check).any(|record| record.id == slot);
        let mut seen = BTreeSet::new();
        let mut next = self.saved.value.clone();
        next.joined.retain(|&[key, session]| {
            if key == session
                || !has("opencode", key)
                || !has(tool_limits::OPENCODE_CONSOLE, session)
                || seen.contains(&key)
                || seen.contains(&session)
            {
                return false;
            }
            seen.extend([key, session]);
            true
        });
        // Even if the settings file can't be written, a missing credential can't block a join.
        let valid = next.joined.clone();
        let saved = self.change(next);
        self.saved.value.joined = valid;
        saved
    }

    pub(super) fn joined_console(&self, key: u64) -> Option<u64> {
        self.saved
            .value
            .joined
            .iter()
            .find_map(|&[own, session]| (own == key && session != key).then_some(session))
    }

    /// Joins two saved accounts, or separates them again.
    #[cfg(any(desktop, test))]
    pub(super) fn set_joined(
        &mut self,
        key: u64,
        session: u64,
        on: bool,
    ) -> Result<(), &'static str> {
        if on && key == session {
            return Err("Choose two different accounts.");
        }
        let mut next = self.saved.value.clone();
        next.joined
            .retain(|own| !own.contains(&key) && !own.contains(&session));
        if on {
            next.joined.push([key, session]);
        }
        self.change(next)
    }

    /// Leaves out the usage items that were unchecked.
    pub(super) fn trim(&mut self, states: &mut [State]) {
        let mut left_out = BTreeSet::new();
        for state in states {
            self.trim_one(state, |id, item| {
                left_out.insert(format!("{id}/{item}"));
            });
        }
        self.left_out = left_out;
    }

    pub(super) fn trim_for_display(&self, states: &mut [State]) {
        for state in states {
            self.trim_one(state, |_, _| {});
        }
    }

    fn trim_one(&self, state: &mut State, mut record_hidden: impl FnMut(&str, &str)) {
        let id = state.provider.entry().id;
        let Some(quota) = &mut state.quota else {
            return;
        };
        if id == OPENAI && self.credits == Some(true) {
            for window in &mut quota.windows {
                window.used = None;
            }
        }
        let mut hides = |item: &str| {
            let hidden = self.hides(id, item);
            if hidden {
                record_hidden(id, item);
            }
            hidden
        };
        quota
            .windows
            .retain(|window| !hides(&window.title(Language::English, false)));
        if quota.windows.iter().any(|window| window.spend.is_some()) && hides(SPEND) {
            for window in &mut quota.windows {
                window.spend = None;
            }
        }
        for account in &mut quota.accounts {
            if account.credits.is_some() && hides(CREDITS) {
                account.credits = None;
            }
            if account.reset_credits.is_some() && hides(RESETS) {
                account.reset_credits = None;
            }
        }
    }

    /// The usage items of a provider that is read now, and the ones that were hidden.
    pub(super) fn items(&self, id: &str, accounts: &[Account]) -> Vec<Item> {
        let mut items: Vec<Item> = Vec::new();
        let mut add = |name: String, shown, reported| {
            if items.iter().all(|known| known.name != name) {
                items.push(Item {
                    name,
                    shown,
                    reported,
                });
            }
        };
        let own = accounts.iter().filter(|own| own.provider.entry().id == id);
        for account in own {
            for window in account.quota.iter().flat_map(|quota| &quota.windows) {
                add(window.title(Language::English, false), true, true);
                if window.spend.is_some() {
                    add(SPEND.into(), true, true);
                }
            }
            let details = account.details();
            if details.is_some_and(|account| account.credits.is_some()) {
                add(CREDITS.into(), true, true);
            }
            if details.is_some_and(|account| account.reset_credits.is_some()) {
                add(RESETS.into(), true, true);
            }
        }
        let hidden = self.saved.value.hidden_items.iter();
        for name in hidden {
            if let Some((own, item)) = name.split_once('/')
                && own == id
            {
                add(item.into(), false, self.left_out.contains(name));
            }
        }
        items
    }

    /// Shows every usage item of a provider again.
    pub(super) fn show_items(&mut self, id: &str) -> Result<(), &'static str> {
        let mut next = self.saved.value.clone();
        let own = |name: &String| name.split_once('/').is_some_and(|(own, _)| own == id);
        next.hidden_items.retain(|name| !own(name));
        self.change(next)
    }

    pub(super) fn show_item(
        &mut self,
        id: &str,
        item: &str,
        shown: bool,
    ) -> Result<(), &'static str> {
        let mut next = self.saved.value.clone();
        let name = format!("{id}/{item}");
        next.hidden_items.retain(|hidden| *hidden != name);
        if !shown {
            next.hidden_items.push(name);
        }
        self.change(next)
    }

    pub(super) fn message(&self) -> Option<&'static str> {
        self.saved.message
    }

    /// The checks the background makes for the enabled tools: one for each saved account,
    /// or the sign-in on this computer without any. Nothing is opened or read here.
    pub(super) fn background(&self, credentials: &Credentials, agy: Option<&Agy>) -> Vec<Wanted> {
        let mut checks = Vec::new();
        for entry in CATALOG.iter().filter(|entry| self.enabled(entry.id)) {
            let own = agy.filter(|_| entry.id == "antigravity");
            if let Some(own) = own.and_then(|agy| agy.checks(|slot| self.is_paused(slot))) {
                checks.extend(own.into_iter().map(|origin| Wanted {
                    tool: entry.id,
                    check: entry.adapters[0],
                    origin,
                }));
                continue;
            }
            let wanted = |check, origin| Wanted {
                tool: entry.id,
                check,
                origin,
            };
            let mut saved = accounts(entry, credentials).peekable();
            let any = saved.peek().is_some();
            // Muse Code and muse.ai have allowances of their own, so both are read.
            if entry.background && (!any || entry.id == "muse") {
                checks.push(wanted(entry.adapters[0], Origin::Cli));
            }
            // Paused accounts don't bring back the sign-in they took the place of.
            let active = saved.filter(|record| !self.is_paused(record.id));
            checks.extend(active.filter_map(|record| {
                let mut adapters = entry.adapters.iter();
                let check = adapters.find(|check| **check == record.check)?;
                Some(wanted(check, Origin::Saved(record.unnamed())))
            }));
            if any || entry.background {
                continue;
            }
            let local = entry.adapters.iter().copied();
            let local = local.filter(|check| tool_limits::reads_a_sign_in(check));
            checks.extend(local.map(|check| wanted(check, Origin::SignIn)));
        }
        let chosen = |id| self.own_sign_in(id) != Some(false);
        checks.retain(|wanted| {
            let (_, own) = OWN_SIGN_INS
                .iter()
                .find(|(id, _)| *id == wanted.tool)
                .unwrap_or(&("", &[]));
            let saved = matches!(wanted.origin, Origin::Saved(_));
            saved || !own.contains(&wanted.check) || chosen(wanted.tool)
        });
        checks
    }

    /// Whether the sign-in of this tool is used, if that is a choice of its own.
    pub(super) fn own_sign_in(&self, id: &str) -> Option<bool> {
        let known = OWN_SIGN_INS.iter().any(|(own, _)| *own == id);
        known.then(|| self.saved.value.own_sign_ins.iter().any(|own| own == id))
    }

    pub(super) fn set_own_sign_in(&mut self, id: &str, on: bool) -> Result<(), &'static str> {
        let mut next = self.saved.value.clone();
        next.own_sign_ins.retain(|own| own != id);
        if on {
            next.own_sign_ins.push(id.into());
        }
        self.change(next)
    }

    pub(super) fn is_paused(&self, account: u64) -> bool {
        self.saved.value.paused.contains(&account)
    }

    /// Whether every saved account of a provider is paused, so nothing is shown of it.
    pub(super) fn rests(&self, entry: &Entry, credentials: &Credentials) -> bool {
        let mut saved = accounts(entry, credentials).peekable();
        // Claude Code and Muse Code go on when their web sessions are paused.
        !matches!(entry.id, CLAUDE | "muse")
            && saved.peek().is_some()
            && saved.all(|record| self.is_paused(record.id))
    }

    pub(super) fn set_paused(&mut self, account: u64, on: bool) -> Result<(), &'static str> {
        let mut next = self.saved.value.clone();
        next.paused.retain(|paused| *paused != account);
        if on {
            next.paused.push(account);
        }
        self.change(next)
    }

    /// Where the user put an account among the others of its provider.
    pub(super) fn account_place(&self, account: u64) -> Option<usize> {
        let mut order = self.saved.value.account_order.iter();
        order.position(|placed| *placed == account)
    }

    /// Moves an account to another row of the accounts of its provider.
    pub(super) fn move_account(
        &mut self,
        shown: &[u64],
        account: u64,
        row: usize,
    ) -> Result<(), &'static str> {
        let mut own: Vec<_> = shown.iter().copied().filter(|id| *id != account).collect();
        own.insert(row.min(own.len()), account);
        let mut next = self.saved.value.clone();
        next.account_order.retain(|placed| !own.contains(placed));
        next.account_order.extend(own);
        self.change(next)
    }

    pub(super) fn codex_in_background(&self) -> bool {
        self.saved.value.codex_in_background && self.enabled(CODEX)
    }

    pub(super) fn asks_claude(&self) -> bool {
        self.saved.value.claude_command && self.enabled(CLAUDE)
    }

    pub(super) fn set_asks_claude(&mut self, on: bool) -> Result<(), &'static str> {
        let mut next = self.saved.value.clone();
        next.claude_command = on;
        self.change(next)
    }

    /// The background checks and the readers of Codex and Claude Code follow the list. Without `background`
    /// nothing is checked.
    pub(super) fn configure(
        &self,
        background: bool,
        saved: limit_settings::Saved,
        credentials: &Credentials,
        agy: Option<&Agy>,
        checks: &mut Checks,
        [codex, claude]: [&mut Limits; 2],
    ) {
        let wanted = if background {
            let mut wanted = self.background(credentials, agy);
            let beside = self.enabled(CODEX).then(|| codex.beside());
            wanted.extend(beside.into_iter().flatten().map(|profile| Wanted {
                tool: CODEX,
                check: CODEX,
                origin: Origin::Codex(profile),
            }));
            if saved.opencode_local {
                add_estimate(&mut wanted);
            }
            wanted
        } else {
            Vec::new()
        };
        checks.configure(wanted, saved);
        codex.configure(saved, background && self.codex_in_background());
        claude.configure(saved, background && self.asks_claude());
    }

    fn change(&mut self, next: Saved) -> Result<(), &'static str> {
        if next == self.saved.value {
            return Ok(());
        }
        self.saved.save(next.clone(), load);
        // A file that can be read again takes the place of the edit.
        if self.saved.value == next {
            return Ok(());
        }
        let message = self.saved.message;
        Err(message.unwrap_or("Could not save the settings."))
    }

    /// Turning Codex or Claude on asks it for its limits in the background from then on.
    pub(super) fn set_enabled(&mut self, id: &str, on: bool) -> Result<(), &'static str> {
        if on == self.enabled(id) {
            return Ok(());
        }
        let mut next = self.saved.value.clone();
        next.enabled.retain(|enabled| enabled != id);
        if on {
            next.enabled.push(id.into());
            next.codex_in_background |= id == CODEX;
            next.claude_command |= id == CLAUDE;
            if self.own_sign_in(id) == Some(false) {
                next.own_sign_ins.push(id.into());
            }
        }
        self.change(next)
    }

    pub(super) fn set_on_home(&mut self, id: &str, on: bool) -> Result<(), &'static str> {
        let mut next = self.saved.value.clone();
        next.home_hidden.retain(|hidden| hidden != id);
        if !on {
            next.home_hidden.push(id.into());
        }
        self.change(next)
    }

    /// Moves an enabled tool to another row of a list.
    pub(super) fn move_to(
        &mut self,
        place: Place,
        id: &str,
        row: usize,
    ) -> Result<(), &'static str> {
        let shown = self.shown_in(place);
        let mut order: Vec<String> = shown.iter().map(|entry| entry.id.into()).collect();
        let Some(from) = order.iter().position(|shown| shown == id) else {
            return Ok(());
        };
        let moved = order.remove(from);
        order.insert(row.min(order.len()), moved);
        let mut next = self.saved.value.clone();
        // A tool that is off, or that only a newer version knows, stays placed.
        let rest = std::mem::take(next.placed_mut(place)).into_iter();
        let rest: Vec<_> = rest.filter(|placed| !order.contains(placed)).collect();
        *next.placed_mut(place) = order.into_iter().chain(rest).collect();
        self.change(next)
    }

    /// The older switches of Codex and Claude Code follow the list.
    pub(super) fn share_switches(&self, limits: &mut limit_settings::Settings) {
        let [codex, claude] = [CODEX, CLAUDE].map(|id| self.enabled(id));
        limits.set_enabled(codex, claude);
    }

    pub(super) fn apply(&mut self, place: Place, change: Change) -> Result<(), &'static str> {
        match change {
            Change::Move(id, row) => self.move_to(place, id, row),
            Change::Show(id, on) => self.set_on_home(id, on),
            Change::Reset => self.reset_order(place),
        }
    }

    fn reset_order(&mut self, place: Place) -> Result<(), &'static str> {
        let mut next = self.saved.value.clone();
        next.placed_mut(place).clear();
        self.change(next)
    }
}

/// The saved accounts of a provider, one kind of credential after the other.
fn accounts<'a>(
    entry: &'a Entry,
    credentials: &'a Credentials,
) -> impl Iterator<Item = &'a Record> {
    let checks = entry.adapters.iter();
    checks.flat_map(|check| credentials.accounts(check))
}

/// The providers a new profile begins with: those of the tools with usage here, and those whose
/// program is installed. This looks at folders and files and starts nothing.
pub(super) fn found(config: &Config) -> Vec<&'static str> {
    let sources = tool_sources(config).into_iter();
    let used = sources.filter(|(_, own)| own.iter().any(|source| source.exists));
    let used: BTreeSet<_> = used.map(|(tool, _)| provider_of(tool)).collect();
    let ids = CATALOG.iter().map(|entry| entry.id);
    ids.filter(|id| used.contains(id) || tool_limits::installed(id))
        .collect()
}

/// Most providers are called like their tool.
fn provider_of(tool: Tool) -> &'static str {
    match tool {
        Tool::Droid => "factory",
        Tool::Zcode => "zai",
        Tool::QoderCn => "qoder",
        Tool::Dsh => "deepseek",
        Tool::Mcode => "minimax",
        tool => tool.id(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::limit_readings::{Provider, Quota, Status, Window};
    use crate::windows::tool_limits::Credential;
    use chrono::{TimeDelta, Utc};

    fn limits(codex: bool, claude: bool) -> limit_settings::Saved {
        let saved = serde_json::json!({"codex": codex, "claude": claude});
        serde_json::from_value(saved).unwrap()
    }

    #[test]
    fn saved_joins_cannot_pair_the_same_slot_or_a_different_provider() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("limit-providers.json"),
            r#"{"enabled":["opencode","openai"],"joined":[[1,1],[1,2],[3,1]]}"#,
        )
        .unwrap();
        let mut providers = Providers::open(root.path(), limits(false, false), None);
        let state = |adapter, slot| State {
            provider: Provider::find(adapter).unwrap(),
            status: Status::Ready,
            quota: None,
            account: Some(slot),
            signed_in: true,
        };
        let mut states = vec![
            state("opencode", 1),
            state("openai-credits", 2),
            state("opencode-console", 3),
        ];
        providers.join(&mut states, Utc::now());
        assert_eq!(states.len(), 3);
        assert!(providers.joined.is_empty());
        assert!(providers.set_joined(1, 1, true).is_err());
    }

    #[test]
    fn removing_either_half_of_a_join_frees_the_other_on_reopening() {
        let root = tempfile::tempdir().unwrap();
        let mut credentials = Credentials::open(root.path());
        let mut save = |check, key: &str| {
            let credential = if check == tool_limits::OPENCODE_CONSOLE {
                format!("__Host-console_session={key}")
            } else {
                key.into()
            };
            credentials
                .save(
                    None,
                    check,
                    &tool_limits::Credential::new(credential, String::new()),
                )
                .unwrap()
        };
        let key1 = save("opencode", "fixture-key-one");
        let key2 = save("opencode", "fixture-key-two");
        let console1 = save(tool_limits::OPENCODE_CONSOLE, "fixture-console-one");
        let console2 = save(tool_limits::OPENCODE_CONSOLE, "fixture-console-two");
        let open = || Providers::open(root.path(), limits(false, false), None);
        let mut providers = open();
        providers.set_joined(key1, console1, true).unwrap();
        providers.set_joined(key2, console2, true).unwrap();
        credentials.remove(console1).unwrap();
        credentials.remove(key2).unwrap();
        let mut providers = open();
        providers.prune_joins(&credentials).unwrap();
        assert_eq!(
            (providers.joined_with(key1), providers.joined_with(console2)),
            (None, None)
        );
        providers.set_joined(key1, console2, true).unwrap();
        assert_eq!(open().joined_with(key1), Some(console2));
    }

    /// The enabled checks as `check` for a CLI, `check?` for a sign-in on this computer
    /// and `check#slot` for a saved account.
    fn checks(providers: &Providers, credentials: &Credentials) -> Vec<String> {
        let checks = providers.background(credentials, None).into_iter();
        let name = |wanted: Wanted| match wanted.origin {
            Origin::Cli | Origin::Codex(_) | Origin::Agy(_) => wanted.check.into(),
            Origin::SignIn => format!("{}?", wanted.check),
            Origin::Saved(record) => format!("{}#{}", wanted.check, record.id),
        };
        checks.map(name).collect()
    }

    #[test]
    fn an_older_profile_gets_no_new_source_without_a_click() {
        let root = tempfile::tempdir().unwrap();
        let older = r#"{"enabled":["kiro","cursor","minimax","grok"],"order":[]}"#;
        std::fs::write(root.path().join("limit-providers.json"), older).unwrap();
        let mut credentials = Credentials::open(root.path());
        let mut providers = Providers::open(root.path(), Default::default(), None);
        let before = ["grok-cli", "minimax?", "minimax-cn?"];
        assert_eq!(checks(&providers, &credentials), before);
        assert_eq!(providers.own_sign_in("grok"), None);
        // A saved cookie is what this profile had, so it goes on.
        let cookie =
            tool_limits::Credential::new("WorkosCursorSessionToken=fixture".into(), String::new());
        let own = credentials.save(None, "cursor", &cookie).unwrap();
        assert_eq!(checks(&providers, &credentials)[0], format!("cursor#{own}"));
        credentials.remove(own).unwrap();

        providers.set_own_sign_in("kiro", true).unwrap();
        assert!(checks(&providers, &credentials).contains(&"kiro-cli".into()));
        providers.set_own_sign_in("kiro", false).unwrap();
        assert_eq!(checks(&providers, &credentials), before);
        // Turning one on again is a new choice.
        for id in ["kiro", "cursor", "minimax"] {
            providers.set_enabled(id, false).unwrap();
            providers.set_enabled(id, true).unwrap();
        }
        let reopened = Providers::open(root.path(), Default::default(), None);
        let all = [
            "cursor?",
            "grok-cli",
            "kiro-cli",
            "minimax?",
            "minimax-cn?",
            "minimax-code?",
            "minimax-code-cn?",
        ];
        assert_eq!(checks(&reopened, &credentials), all);
    }

    fn shown(providers: &Providers) -> Vec<&'static str> {
        providers.shown().iter().map(|entry| entry.id).collect()
    }

    #[test]
    fn openai_needs_its_plugin_and_can_show_the_balance_alone() {
        let folder = tempfile::tempdir().unwrap();
        let mut credentials = Credentials::open(folder.path());
        let session = Credential::new("sess-fixture".into(), "org-fixture".into());
        credentials.save(None, "openai-credits", &session).unwrap();
        let mut providers = Providers::open(folder.path(), Default::default(), None);
        assert!(!providers.offers(OPENAI) && providers.offers("zai"));
        assert!(providers.set_credits(Some(false)) && !providers.set_credits(Some(false)));
        providers.set_enabled(OPENAI, true).unwrap();
        assert_eq!(providers.background(&credentials, None).len(), 1);

        let mut window = Window::named("API credits".into(), None, Some(60.0), None, None);
        window.amount = Some("$8.00".into());
        let provider = Provider::find("openai-credits").unwrap();
        let quota = Quota::read(provider, Utc::now(), TimeDelta::minutes(5), vec![window]);
        let mut state = State {
            provider,
            status: Status::Ready,
            quota: Some(quota),
            account: None,
            signed_in: false,
        };
        let value = |state: &State| {
            state.quota.as_ref().unwrap().windows[0].value(Language::English, false)
        };
        providers.trim(std::slice::from_mut(&mut state));
        assert_eq!(value(&state), "40%");
        providers.set_credits(Some(true));
        providers.trim(std::slice::from_mut(&mut state));
        assert_eq!(value(&state), "$8.00");

        // Nothing is asked without the plugin, also when the tool is still turned on.
        providers.set_credits(None);
        assert!(!providers.enabled(OPENAI) && providers.background(&credentials, None).is_empty());
        providers.forget_openai(&mut credentials).unwrap();
        assert_eq!(credentials.accounts("openai-credits").count(), 0);
        providers.set_credits(Some(false));
        assert!(!providers.enabled(OPENAI));
    }

    #[test]
    fn the_catalogue_keeps_the_desktop_order_and_covers_every_check() {
        let ids: Vec<_> = CATALOG.iter().map(|entry| entry.id).collect();
        assert_eq!(
            ids.join(" "),
            "claude codex opencode hermes cursor antigravity cline factory kimi grok copilot zed \
             commandcode mimo muse zai zaiteam kiro workbuddy qoder deepseek devin minimax \
             mistral gemini typesafe openrouter volcengine ollama trae alibaba stepfun notion manus \
             hark opendesign vercel thirdparty openai"
        );
        let labels: Vec<_> = ["claude", "zai", "factory", "minimax"]
            .into_iter()
            .map(|id| find(id).unwrap())
            .map(|entry| (entry.label, entry.settings_label, entry.color))
            .collect();
        assert_eq!(
            labels,
            [
                ("Claude", "Claude", "claude"),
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
    fn an_estimate_is_added_only_beside_one_check_of_opencode() {
        let check = |tool, check| Wanted {
            tool,
            check,
            origin: Origin::SignIn,
        };
        let one = [check("kimi", "kimi"), check("opencode", "opencode")];
        let two = [one[1].clone(), check("opencode", "opencode-console")];
        for (checks, place) in [(&one[..], Some(2)), (&two[..], None), (&one[..1], None)] {
            let mut wanted = checks.to_vec();
            add_estimate(&mut wanted);
            let estimate = |check: &Wanted| check.check == tool_limits::OPENCODE_LOCAL;
            assert_eq!(wanted.iter().position(estimate), place);
        }
    }

    #[test]
    fn an_older_profile_keeps_its_choices_and_checks_nothing_new() {
        for (settings, preferred, expected, dashboard) in [
            (limits(true, true), None, &["claude", "codex"][..], "claude"),
            (
                limits(true, true),
                Some(CODEX),
                &["claude", "codex"],
                "codex",
            ),
            (limits(false, true), None, &["claude"], "claude"),
            (limits(false, false), Some(CLAUDE), &[], ""),
        ] {
            let root = tempfile::tempdir().unwrap();
            let providers = Providers::open(root.path(), settings, preferred);
            assert_eq!(shown(&providers), expected);
            assert_eq!(providers.is_ordered(Place::Dashboard), preferred.is_some());
            let first = providers.shown_in(Place::Dashboard);
            assert_eq!(first.first().map_or("", |entry| entry.id), dashboard);
            let credentials = Credentials::open(root.path());
            assert!(providers.background(&credentials, None).is_empty());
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
            let open = || Providers::open(root.path(), Default::default(), None);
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
        let open = || Providers::open(root.path(), limits(true, true), None);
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
        providers.move_to(Place::Limits, CODEX, 0).unwrap();
        assert_eq!(shown(&open()), ["codex", "muse"]);
        let saved = load(&path).unwrap();
        assert_eq!(saved.enabled, ["muse", "later", "codex"]);
        assert_eq!(saved.order, ["codex", "muse", "later"]);
        // Each list has its own order, which another one doesn't change.
        providers.set_enabled("kimi", true).unwrap();
        providers.move_to(Place::Home, "kimi", 0).unwrap();
        providers.move_to(Place::Home, "kimi", 9).unwrap();
        providers.move_to(Place::Dashboard, "kimi", 0).unwrap();
        let order = |place| -> Vec<_> {
            let shown = open().shown_in(place).into_iter();
            shown.map(|entry| entry.id).collect()
        };
        assert_eq!(order(Place::Home), ["codex", "muse", "kimi"]);
        assert_eq!(order(Place::Dashboard), ["kimi", "codex", "muse"]);
        assert_eq!(order(Place::Limits), ["codex", "muse", "kimi"]);
        providers.reset_order(Place::Dashboard).unwrap();
        assert!(!open().is_ordered(Place::Dashboard));
        providers.set_on_home("muse", false).unwrap();
        assert!(!open().on_home("muse") && open().on_home(CODEX));
        // Only turning Codex on asks it in the background.
        assert!(!providers.codex_in_background());
        providers.set_enabled(CODEX, false).unwrap();
        providers.set_enabled(CODEX, true).unwrap();
        assert!(providers.codex_in_background());

        // Claude Code is asked once Claude is turned on, until its own switch is off.
        assert!(!providers.asks_claude());
        providers.set_enabled(CLAUDE, false).unwrap();
        providers.set_enabled(CLAUDE, true).unwrap();
        assert!(open().asks_claude());
        providers.set_asks_claude(false).unwrap();
        assert!(!open().asks_claude());
    }

    #[test]
    fn saved_accounts_and_local_sign_ins_are_used_only_for_an_enabled_tool() {
        let root = tempfile::tempdir().unwrap();
        let mut credentials = Credentials::open(root.path());
        let key = |key: &str| tool_limits::Credential::new(key.into(), String::new());
        let [first, second, zai] = [
            ("deepseek", "fixture-a"),
            ("deepseek", "fixture-b"),
            ("zai-cn", "fixture-c"),
        ]
        .map(|(check, text)| credentials.save(None, check, &key(text)).unwrap());
        let mut providers = Providers::open(root.path(), limits(true, true), None);
        assert!(checks(&providers, &credentials).is_empty());
        for id in ["deepseek", "zai", "minimax", "qoder", "muse"] {
            providers.set_enabled(id, true).unwrap();
        }
        // Qoder keeps its sign-in in a browser, so there is nothing to read.
        let expected = [
            "muse",
            &format!("zai-cn#{zai}"),
            &format!("deepseek#{first}"),
            &format!("deepseek#{second}"),
            "minimax?",
            "minimax-cn?",
            "minimax-code?",
            "minimax-code-cn?",
        ];
        assert_eq!(checks(&providers, &credentials), expected);

        // A paused account isn't checked, and the sign-in here doesn't stand in for it.
        providers.set_paused(zai, true).unwrap();
        providers.set_paused(first, true).unwrap();
        let mut providers = Providers::open(root.path(), limits(true, true), None);
        let active = [
            "muse",
            &format!("deepseek#{second}"),
            "minimax?",
            "minimax-cn?",
            "minimax-code?",
            "minimax-code-cn?",
        ];
        assert_eq!(checks(&providers, &credentials), active);
        let rests = |id| providers.rests(find(id).unwrap(), &credentials);
        assert_eq!(
            ["zai", "deepseek", "minimax"].map(rests),
            [true, false, false]
        );
        for account in [zai, first] {
            providers.set_paused(account, false).unwrap();
        }
        assert_eq!(checks(&providers, &credentials), expected);

        // The order of one provider leaves the others alone.
        let places =
            |providers: &Providers| [first, second, zai].map(|id| providers.account_place(id));
        assert_eq!(places(&providers), [None; 3]);
        providers.move_account(&[first, second], second, 0).unwrap();
        assert_eq!(places(&providers), [Some(1), Some(0), None]);
        providers.move_account(&[zai], zai, 5).unwrap();
        providers.move_account(&[second, first], second, 1).unwrap();
        let [one, two, other] = places(&providers).map(Option::unwrap);
        assert!(one < two && other < one);
        providers.set_enabled("deepseek", false).unwrap();
        credentials.remove(zai).unwrap();
        let web = credentials.save(None, "muse-web", &key("hatch_sess=fixture"));
        let web = web.unwrap();
        // A saved session of muse.ai doesn't end the check of Muse Code.
        let both = ["muse", &format!("muse-web#{web}")];
        assert_eq!(checks(&providers, &credentials)[..2], both);
        credentials.remove(web).unwrap();
        let expected = [
            "muse",
            "zai?",
            "zai-cn?",
            "minimax?",
            "minimax-cn?",
            "minimax-code?",
            "minimax-code-cn?",
        ];
        assert_eq!(checks(&providers, &credentials), expected);
    }

    #[test]
    fn an_unreadable_file_falls_back_to_the_older_settings() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("limit-providers.json");
        std::fs::write(&path, "{").unwrap();
        let mut providers = Providers::open(root.path(), limits(false, true), None);
        assert_eq!(shown(&providers), ["claude"]);
        assert_eq!(std::fs::read(&path).unwrap(), b"{");
        providers.set_enabled(CODEX, true).unwrap();
        assert_eq!(shown(&providers), ["claude", "codex"]);
        let kept = root.path().join("limit-providers.unreadable-1.json");
        assert_eq!(std::fs::read(kept).unwrap(), b"{");
    }

    #[test]
    fn a_hidden_item_stays_hidden_under_its_new_name() {
        let root = tempfile::tempdir().unwrap();
        let mut older = Saved::new(&["copilot"], &[]);
        let hidden = ["copilot/Premium requests", "copilot/Bonus", "kiro/Bonus"];
        older.hidden_items = hidden.map(Into::into).into();
        let path = root.path().join("limit-providers.json");
        std::fs::write(&path, serde_json::to_vec(&older).unwrap()).unwrap();
        let providers = Providers::open(root.path(), limits(false, false), None);
        assert!(providers.hides("copilot", "Premium"));
        assert!(!providers.hides("copilot", "Premium requests"));
        assert!(providers.hides("copilot", "Bonus") && providers.hides("kiro", "Bonus"));
    }

    #[test]
    fn a_new_profile_begins_with_the_providers_of_the_tools_here() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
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
        // Other tools bring their providers too, also those with another name.
        let ids = CATALOG.map(|entry| entry.id);
        let folder = root.path().join("home/.zcode/projects/one");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("session.jsonl"), "{}").unwrap();
        assert!(found(&config).contains(&"zai"));
        let known = Tool::ALL.into_iter().map(provider_of);
        assert!(known.filter(|id| ids.contains(id)).count() > 20);
    }
}
