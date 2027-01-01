use super::cursor_sync::Sync;
use super::display_options::Options;
use super::installed_tools::Finder;
use super::limit_credentials::Credentials;
use super::profile_json::{self, Stored};
use super::tool_details::{Details, Press, UNREAD, Usage};
use super::tool_list::{self, Found, SavedTool};
use super::wsl_panel::Panel;
use super::{amp_sync, antigravity_sync};
use crate::collection::{Cadence, DEFAULT_TREND_MINUTES, TREND_MINUTES};
use crate::desktop_locale::{self, Language, fill, phrase};
use crate::desktop_look::rows::{
    button_row, button_row_as, card, hint_fits, menu_with, no_line, note, switch_row, text_edit,
    text_width, undo_menu,
};
use crate::usage::{Config, FullScan, Tool, codex_work};
use chrono::{Local, Utc};
use eframe::egui::{self, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Component, Path, PathBuf, Prefix};
use std::time::Duration;

const MAX_FOLDERS_PER_TOOL: usize = crate::usage::tokscale_inputs::PER_TOOL;

/// Makes `cursor_cache` the only folder the scanner reads for Cursor. `own` is where the
/// synced usage goes, so a folder in it was never somebody else's choice.
fn configure_cursor(config: &Config, own: &Path) -> io::Result<()> {
    if config.cursor_conflict()? {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    configure_scanner_root(
        config,
        Tool::Cursor,
        &config.cursor_cache,
        config.uses_private_cursor_cache(),
        Some(own),
    )
}

pub(super) fn configure_antigravity(config: &Config) -> io::Result<()> {
    let private = config.cache.join("antigravity-cache/sessions");
    configure_scanner_root(
        config,
        Tool::Antigravity,
        &config.antigravity_cache,
        config.antigravity_cache == private,
        None,
    )
}

fn configure_scanner_root(
    config: &Config,
    tool: Tool,
    root: &Path,
    built_in: bool,
    own: Option<&Path>,
) -> io::Result<()> {
    let path = config.cache.join("settings.json");
    let mut settings: Map<String, Value> = profile_json::read(&path)?;
    let scanner = settings
        .entry("scanner")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or(io::ErrorKind::InvalidData)?;
    let sources = scanner
        .entry("extraScanPaths")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or(io::ErrorKind::InvalidData)?;
    let selected_root = serde_json::to_value([root])?;
    if built_in {
        let ours = |value: &Value| {
            let folders = value.as_array().map(Vec::as_slice).unwrap_or_default();
            let folder = |value: &Value| Some(Path::new(value.as_str()?).starts_with(own?));
            folders.first().and_then(folder) == Some(true)
        };
        if sources.get(tool.id()).is_some_and(ours) {
            sources.remove(tool.id());
            return profile_json::write(&path, &settings);
        }
        // An explicit scanner config can belong to the caller. The scanner
        // already discovers this directory without a settings write.
        return if sources.get(tool.id()).is_none_or(|value| {
            *value == selected_root || value.as_array().is_some_and(Vec::is_empty)
        }) {
            Ok(())
        } else {
            Err(io::ErrorKind::AlreadyExists.into())
        };
    }
    if sources.get(tool.id()) == Some(&selected_root) {
        return Ok(());
    }
    sources.insert(tool.id().into(), selected_root);
    profile_json::write(&path, &settings)
}

/// Where the usage of Cursor comes from. Only one counts, so nothing counts twice.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum CursorSource {
    #[default]
    Exports,
    Sync,
}

impl CursorSource {
    fn label(self) -> &'static str {
        match self {
            Self::Exports => "Account exports",
            Self::Sync => "Sync with Cursor",
        }
    }

    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

fn is_zero(number: &u32) -> bool {
    *number == 0
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
struct Profile {
    extra_roots: BTreeMap<SavedTool, Vec<PathBuf>>,
    cadence: Cadence,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    auto_prices: bool,
    trend_minutes: u64,
    preserve_deleted: bool,
    catpaw: bool,
    scan_wsl: bool,
    /// CatPaw is the only tool that starts untracked, so it has its own setting.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    untracked: BTreeSet<SavedTool>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    codex_work: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    codex_cloud: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    hide_codex_work: bool,
    #[serde(
        deserialize_with = "profile_json::read_known",
        skip_serializing_if = "CursorSource::is_default"
    )]
    cursor_source: CursorSource,
    /// Whether Cursor may be asked. What came before counts either way.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    cursor_sync: bool,
    /// Whether Amp's program may be asked for the threads of its account.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    amp_sync: bool,
    /// Ask the running editor for the sessions that only it can read.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    antigravity_sync: bool,
    /// The folder of the synced usage. After deleting it another one begins, because the
    /// archive keeps the days of each folder apart.
    #[serde(skip_serializing_if = "is_zero")]
    cursor_folder: u32,
}

impl Profile {
    fn untracked(&self) -> BTreeSet<Tool> {
        let mut tools: BTreeSet<_> = self.untracked.iter().filter_map(SavedTool::known).collect();
        if !self.catpaw {
            tools.insert(Tool::CatPaw);
        }
        tools
    }

    fn set_untracked(&mut self, mut tools: BTreeSet<Tool>) {
        self.catpaw = !tools.remove(&Tool::CatPaw);
        self.untracked.retain(|tool| tool.known().is_none());
        self.untracked
            .extend(tools.into_iter().map(SavedTool::Known));
    }
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            extra_roots: BTreeMap::new(),
            cadence: Cadence::Live,
            auto_prices: false,
            trend_minutes: DEFAULT_TREND_MINUTES,
            preserve_deleted: true,
            catpaw: false,
            scan_wsl: false,
            untracked: BTreeSet::new(),
            codex_work: false,
            codex_cloud: false,
            hide_codex_work: false,
            cursor_source: CursorSource::default(),
            cursor_sync: false,
            amp_sync: false,
            antigravity_sync: false,
            cursor_folder: 0,
        }
    }
}

fn load(path: &Path, base: &Config) -> io::Result<Profile> {
    let mut saved: Profile = profile_json::read(path)?;
    if !TREND_MINUTES.contains(&saved.trend_minutes) {
        saved.trend_minutes = DEFAULT_TREND_MINUTES;
    }
    saved.untracked.remove(&SavedTool::Known(Tool::CatPaw));
    if saved.untracked().len() == Tool::ALL.len() {
        saved.untracked.retain(|tool| tool.known().is_none());
    }
    let defaults = base.default_roots();
    saved.extra_roots.retain(|tool, folders| {
        let Some(tool) = tool.known() else {
            return true;
        };
        let mut distinct = Vec::new();
        for folder in folders
            .iter()
            .take(crate::usage::tokscale_inputs::TOTAL)
            .filter_map(|path| clean_path(path).ok())
        {
            if !is_covered(&defaults, tool, &folder, &distinct) {
                remove_children(&mut distinct, &folder);
                distinct.push(folder);
            }
        }
        distinct.sort_by_key(|path| path_key(path));
        distinct.truncate(MAX_FOLDERS_PER_TOOL);
        *folders = distinct;
        !folders.is_empty()
    });
    Ok(saved)
}

pub(super) struct Settings {
    base: Config,
    saved: Stored<Profile>,
    cursor: Sync,
    amp: amp_sync::Sync,
    antigravity: antigravity_sync::Sync,
    /// Why Cursor isn't collected.
    cursor_error: Option<&'static str>,
    /// Some synced usage couldn't be deleted.
    cursor_kept: bool,
    tool: Tool,
    input: String,
    scan: Scan,
    tool_scan: Option<ToolScan>,
    clear: Clear,
    /// Sessions kept only by the archive, once a session list has counted them.
    retained: Option<usize>,
    wsl: Panel,
    installed: Finder,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Scan {
    #[default]
    Idle,
    Running,
    Finished(FullScan),
}

struct ToolScan {
    tool: Tool,
    outcome: Option<Result<(), &'static str>>,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Clear {
    #[default]
    Idle,
    Confirming,
    Running,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Change {
    None,
    Restart,
    FullScan,
    ToolScan(Tool),
    ClearArchive,
    /// Whether the Tools list keeps the two versions of Qoder apart.
    SeparateQoder(bool),
}

impl Settings {
    pub(super) fn open(base: Config) -> Self {
        let path = base.state_root().join("collection.json");
        let saved = Stored::open(path, |path| load(path, &base));
        remove_deleted(&base, saved.value.cursor_folder);
        Self {
            cursor: Sync::open(base.scanner.clone(), base.state_root()),
            amp: amp_sync::Sync::default(),
            antigravity: antigravity_sync::Sync::default(),
            cursor_error: base.cursor_error,
            cursor_kept: false,
            saved,
            base,
            tool: Tool::Codex,
            input: String::new(),
            scan: Scan::default(),
            tool_scan: None,
            clear: Clear::default(),
            retained: None,
            wsl: Panel::default(),
            installed: Finder::default(),
        }
    }

    /// The settings for a collector that starts now. The WSL rows show what it reads.
    pub(super) fn collector_config(&mut self) -> Config {
        if self.saved.value.cursor_source == CursorSource::Sync {
            // It can only be watched for the first usage once it is there.
            let _ =
                std::fs::create_dir_all(synced_folder(&self.base, self.saved.value.cursor_folder));
        }
        let configured = configure_cursor(&self.config(), &synced_root(&self.base));
        self.cursor_error = configured.err().map(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                "Cursor collection found more than one export folder."
            } else {
                "The scanner settings could not be saved for the Cursor export folder."
            }
        });
        let config = self.config();
        self.wsl.follow(config.clone());
        self.installed.scanned();
        self.base.left_out.clear();
        config
    }

    pub(super) fn config(&self) -> Config {
        Config {
            extra_roots: self
                .extra_roots()
                .map(|(tool, folders)| (tool, folders.clone()))
                .collect(),
            cadence: self.saved.value.cadence,
            auto_prices: self.saved.value.auto_prices,
            trend_interval: Duration::from_secs(self.saved.value.trend_minutes * 60),
            preserve_deleted: self.saved.value.preserve_deleted,
            untracked: self.saved.value.untracked(),
            codex_work: codex_work::Choice {
                collect: self.saved.value.codex_work,
                cloud: self.saved.value.codex_cloud,
                show: !self.saved.value.hide_codex_work,
            },
            scan_wsl: self.saved.value.scan_wsl,
            cursor_cache: match self.saved.value.cursor_source {
                CursorSource::Exports => self.base.cursor_cache.clone(),
                CursorSource::Sync => synced_folder(&self.base, self.saved.value.cursor_folder),
            },
            cursor_error: self.cursor_error,
            codex_work_walk: Default::default(),
            whole_reports: Default::default(),
            kept: Default::default(),
            wsl_sources: Default::default(),
            ..self.base.clone()
        }
    }

    /// Asks Cursor for new usage when that is turned on and due. `allowed` is false in
    /// benchmarks and while the app closes. Returns when to look again.
    pub(super) fn sync_cursor(
        &mut self,
        credentials: &Credentials,
        allowed: bool,
        wake: impl Fn() + Send + 'static,
    ) -> Option<Duration> {
        let saved = &self.saved.value;
        if saved.cursor_source != CursorSource::Sync && !self.cursor.running() {
            return None;
        }
        let on = allowed
            && saved.cursor_source == CursorSource::Sync
            && saved.cursor_sync
            && !saved.untracked().contains(&Tool::Cursor);
        let folder = synced_folder(&self.base, saved.cursor_folder);
        self.cursor.poll(on, &folder, credentials, Utc::now(), wake)
    }

    /// Gets the threads of Amp's account and the sessions of Antigravity's editor when that is
    /// turned on and due. Returns when to look again and whether new ones came.
    pub(super) fn sync_tools(
        &mut self,
        allowed: bool,
        wake: impl Fn() + Clone + Send + 'static,
    ) -> (Option<Duration>, bool) {
        let saved = &self.saved.value;
        let tracked = |tool| allowed && !saved.untracked().contains(&tool);
        let amp = saved.amp_sync && tracked(Tool::Amp);
        let antigravity = saved.antigravity_sync && tracked(Tool::Antigravity);
        let (next, threads) = self.amp.poll(amp, &self.base, wake.clone());
        let (soon, sessions) = self.antigravity.poll(antigravity, &self.base, wake);
        (next.into_iter().chain(soon).min(), threads || sessions)
    }

    pub(super) fn refresh_tools(&mut self) {
        self.amp.refresh();
        self.antigravity.refresh();
    }

    /// Asks Cursor again at the next look, if that is turned on.
    pub(super) fn refresh_cursor(&mut self) {
        self.cursor.refresh();
    }

    /// Ends a sync, for a closing app. Its temporary folder is gone when this returns.
    pub(super) fn stop_cursor_sync(&mut self) {
        self.cursor.stop();
    }

    /// Deletes the synced usage and turns the sync off. Returns whether the settings changed.
    fn delete_synced(&mut self) -> bool {
        self.cursor.stop();
        let old = self.saved.value.cursor_folder;
        let next = old.saturating_add(1);
        let changed = self.save(|profile| {
            profile.cursor_sync = false;
            profile.cursor_folder = next;
        });
        // The first edit after a failed read can load the saved settings instead.
        if changed && self.saved.value.cursor_folder == next {
            self.cursor_kept = remove_folder(&synced_folder(&self.base, old)).is_err();
        }
        changed
    }

    fn extra_roots(&self) -> impl Iterator<Item = (Tool, &Vec<PathBuf>)> {
        let saved = self.saved.value.extra_roots.iter();
        saved.filter_map(|(tool, folders)| Some((tool.known()?, folders)))
    }

    pub(super) fn interval(&self) -> Duration {
        self.saved.value.cadence.interval()
    }

    /// An old scan ends without an answer when the collector restarts. A clear still answers.
    pub(super) fn restarted(&mut self, clearing: bool) {
        self.scan = Scan::Idle;
        self.tool_scan = None;
        self.retained = None;
        if clearing {
            self.clear = Clear::Running;
        }
    }

    /// New usage arrived, so the folders can have changed too.
    pub(super) fn scanned(&mut self) {
        self.installed.scanned();
    }

    pub(super) fn scan_finished(&mut self, outcome: FullScan) {
        self.scan = Scan::Finished(outcome);
    }

    pub(super) fn tool_scan_started(&mut self, tool: Tool) {
        self.tool_scan = Some(ToolScan {
            tool,
            outcome: None,
        });
    }

    pub(super) fn tool_scan_finished(&mut self, tool: Tool, outcome: Result<(), &'static str>) {
        if let Some(scan) = self.tool_scan.as_mut().filter(|scan| scan.tool == tool) {
            scan.outcome = Some(outcome);
        }
    }

    fn scanning(&self) -> bool {
        self.scan == Scan::Running
            || self
                .tool_scan
                .as_ref()
                .is_some_and(|scan| scan.outcome.is_none())
    }

    pub(super) fn archive_cleared(&mut self, cleared: bool) {
        self.clear = if cleared { Clear::Idle } else { Clear::Failed };
        self.retained = cleared.then_some(0);
    }

    pub(super) fn count_retained(&mut self, count: usize) {
        self.retained = Some(count);
    }

    fn add_folder(&mut self) -> Result<bool, &'static str> {
        let path = clean_path(Path::new(self.input.trim()))?;
        if !path.is_dir() {
            return Err("Choose an existing folder.");
        }
        let mut folders = self
            .saved
            .value
            .extra_roots
            .get(&SavedTool::Known(self.tool))
            .cloned()
            .unwrap_or_default();
        if is_covered(&self.base.default_roots(), self.tool, &path, &folders) {
            return Err("This folder is already covered by another source.");
        }
        remove_children(&mut folders, &path);
        if folders.len() >= MAX_FOLDERS_PER_TOOL {
            return Err("A tool can have up to 16 extra folders.");
        }
        let others: usize = self
            .extra_roots()
            .filter(|(tool, _)| *tool != self.tool)
            .map(|(_, paths)| paths.len())
            .sum();
        if others + folders.len() >= crate::usage::tokscale_inputs::TOTAL {
            return Err("Extra folders are limited to 64.");
        }
        folders.push(path.clone());
        folders.sort_by_key(|path| path_key(path));
        let tool = SavedTool::Known(self.tool);
        let changed = self.save(|profile| {
            profile.extra_roots.insert(tool.clone(), folders);
        });
        // The first edit after a failed read can load the saved folders instead.
        let folders = self.saved.value.extra_roots.get(&tool);
        if folders.is_some_and(|folders| folders.contains(&path)) {
            self.input.clear();
        }
        Ok(changed)
    }

    /// Saves one edit right away and returns whether the settings changed.
    fn save(&mut self, edit: impl FnOnce(&mut Profile)) -> bool {
        let mut next = self.saved.value.clone();
        edit(&mut next);
        self.saved.save(next, |path| load(path, &self.base))
    }

    pub(super) fn auto_prices(&self) -> bool {
        self.saved.value.auto_prices
    }

    pub(super) fn set_auto_prices(&mut self, enabled: bool) {
        self.save(|profile| profile.auto_prices = enabled);
    }

    pub(super) fn set_cadence(&mut self, cadence: Cadence) -> Change {
        if self.save(|profile| profile.cadence = cadence) {
            Change::Restart
        } else {
            Change::None
        }
    }

    /// Looks for the tools' folders when the settings open.
    pub(super) fn look(&mut self, ui: &Ui) {
        if self.installed.is_due(ui) {
            let config = self.config();
            self.installed.start(ui, config);
        }
    }

    fn found(&self, tool: Tool, used: bool) -> Found {
        let sources = self.installed.found();
        let source = sources.map(|sources| {
            let mut sources = sources.get(&tool).into_iter().flatten();
            sources.any(|source| source.exists) || self.wsl.tools().any(|inside| inside == tool)
        });
        let syncs = tool == Tool::Cursor && self.saved.value.cursor_source == CursorSource::Sync;
        Found {
            used,
            source,
            unread: self.base.left_out.has(Some(tool)),
            failing: syncs && self.cursor.needs_attention(),
        }
    }

    pub(super) fn summary(
        &self,
        language: Language,
        tools: &tool_list::Settings,
        used: impl Fn(Tool) -> bool,
    ) -> String {
        let untracked = self.saved.value.untracked();
        tools.summary(language, &untracked, |tool| self.found(tool, used(tool)))
    }

    /// `used` tells which tools have usage, and `usage` how much one has.
    pub(super) fn ui(
        &mut self,
        ui: &mut Ui,
        tools: &mut tool_list::Settings,
        used: impl Fn(Tool) -> bool,
        usage: impl Fn(Tool) -> Usage,
    ) -> Change {
        let mut change = Change::None;
        let shown = self.saved.value.clone();
        let mut next = shown.clone();
        let mut untracked = next.untracked();
        self.look(ui);
        let mut press = None;
        let details = |ui: &mut Ui, tool: Tool| {
            let sources = self.installed.found().and_then(|found| found.get(&tool));
            let tracked = !shown.untracked().contains(&tool);
            let added = shown.extra_roots.get(&SavedTool::Known(tool));
            let details = Details {
                sources: sources.map_or(&[], Vec::as_slice),
                home: &self.base.scanner_home,
                added: added.map_or(&[], Vec::as_slice),
                in_wsl: self.wsl.tools().any(|inside| inside == tool),
                tracked,
                unread: self.base.left_out.has(Some(tool)),
                collection: if !tracked {
                    "Not tracked"
                } else if tool == Tool::Cursor && shown.cursor_source == CursorSource::Sync {
                    CursorSource::Sync.label()
                } else {
                    "Read directly from local data"
                },
                synced: if tracked
                    && tool == Tool::Cursor
                    && shown.cursor_source == CursorSource::Sync
                {
                    self.cursor.report(desktop_locale::language(ui))
                } else {
                    Vec::new()
                },
                usage: usage(tool),
                today: Local::now().date_naive(),
                scanning: self.scanning(),
                scan_note: self
                    .tool_scan
                    .as_ref()
                    .filter(|scan| scan.tool == tool)
                    .map(|scan| match scan.outcome {
                        None => "Scanning today's usage…",
                        Some(Ok(())) => "Today's usage updated.",
                        Some(Err(note)) => note,
                    }),
                minimax_wsl: tool == Tool::Mcode && self.wsl.tools().any(|inside| inside == tool),
                separate: matches!(tool, Tool::Qoder | Tool::QoderCn)
                    .then(|| Options::of(ui.ctx()).separate_qoder),
            };
            press = details.ui(ui).map(|press| (tool, press)).or(press.take());
        };
        tools.ui(
            ui,
            &mut untracked,
            |tool| self.found(tool, used(tool)),
            details,
        );
        match press {
            Some((tool, Press::Scan)) => {
                change = Change::ToolScan(tool);
            }
            Some((_, Press::Separate(separate))) => change = Change::SeparateQoder(separate),
            Some((_, Press::Reveal(path))) => {
                super::advanced_settings::open_folder(&path);
            }
            Some((tool, Press::Remove(path))) => {
                if let Some(folders) = next.extra_roots.get_mut(&SavedTool::Known(tool)) {
                    folders.retain(|folder| *folder != path);
                }
                next.extra_roots.retain(|_, folders| !folders.is_empty());
            }
            None => {}
        }
        next.set_untracked(untracked);
        card(ui, "Usage collection", |ui| {
            let (value, first) = (&mut next.cadence, Cadence::Live);
            let all = Cadence::CHOICES;
            undo_menu(
                ui,
                "Collection frequency",
                value,
                all,
                Cadence::label,
                first,
            );
            note(ui, next.cadence.description());
            no_line(ui);
            let language = desktop_locale::language(ui);
            let label = |minutes| language.fill("{n}m", &[("n", &minutes)]);
            let (value, first) = (&mut next.trend_minutes, DEFAULT_TREND_MINUTES);
            undo_menu(
                ui,
                "Trend scan interval",
                value,
                TREND_MINUTES,
                label,
                first,
            );
            no_line(ui);
            let running = self.scanning();
            let label = if running { "Scanning…" } else { "Start scan" };
            if button_row(ui, "Full scan", label, !running).clicked() {
                self.scan = Scan::Running;
                change = Change::FullScan;
            }
            note(
                ui,
                "Rescan all usage on this device after importing or correcting older records.",
            );
            // These name no tool, so no row of the list can say it.
            if self.base.left_out.has(None) {
                note(ui, UNREAD);
            }
            if let Scan::Finished(outcome) = self.scan {
                note(
                    ui,
                    match outcome {
                        FullScan::Done => "Scan complete.",
                        FullScan::HistoryFailed => {
                            "Usage updated. Trends could not be refreshed. Try again."
                        }
                        FullScan::Failed => {
                            "Scan could not complete. Check that the app collects usage on this device, then try again."
                        }
                    },
                );
            }
        });
        if !next.untracked().contains(&Tool::Codex) {
            card(ui, "Codex Work", |ui| {
                switch_row(ui, "Collect local Codex Work usage", &mut next.codex_work);
                note(
                    ui,
                    "Experimental. Counts tasks from ChatGPT's Chat and Work tabs that run on this computer and that Codex keeps no log of. While they can run, the app connects to OpenAI with your Codex sign-in and reads the list of these tasks, with their names, models, folders and token counts. It sends no prompts, files or usage. The first reading after connecting is only the starting point, so short tasks can be missed.",
                );
                switch_row(ui, "Collect Codex cloud usage", &mut next.codex_cloud);
                note(
                    ui,
                    "Experimental. Counts Codex cloud tasks that were started in ChatGPT's app on this computer. The app looks up on this computer which tasks those are. Once there are any, it stays connected to OpenAI with your Codex sign-in and reads the list of your cloud tasks, with their names, models, folders and token counts. It sends no prompts, files or usage. The first reading after connecting is only the starting point, so short tasks can be missed.",
                );
                let mut show = !next.hide_codex_work;
                switch_row(ui, "Show local Codex Work and cloud task usage", &mut show);
                next.hide_codex_work = !show;
                note(
                    ui,
                    "Turning this off leaves the recorded tasks out of the totals and keeps them.",
                );
            });
        }
        let mut delete = false;
        if !next.untracked().contains(&Tool::Cursor) {
            card(ui, "Cursor usage", |ui| {
                menu_with(ui, "Usage source", next.cursor_source.label(), |ui| {
                    for source in [CursorSource::Exports, CursorSource::Sync] {
                        let label = phrase(ui, source.label());
                        ui.selectable_value(&mut next.cursor_source, source, label);
                    }
                });
                note(
                    ui,
                    "Only the chosen source counts, so exports and synced usage never count twice.",
                );
                if let Some(message) = self.cursor_error {
                    note(ui, message);
                }
                if next.cursor_source == CursorSource::Exports {
                    note(
                        ui,
                        "Reads export files on this computer and asks Cursor for nothing.",
                    );
                    return;
                }
                switch_row(ui, "Ask Cursor for usage", &mut next.cursor_sync);
                note(
                    ui,
                    "Off until you turn it on, also when AI Tool Limits already uses the session token. At most once an hour, the app sends Cursor the token saved there and asks for your billing usage since October 1, 2026. Until Cursor has that for the account, it also asks for the older usage list. A session token gives access to your whole Cursor account, not only to usage. It is stored encrypted, and a temporary folder that only your Windows account can open holds it during a sync.",
                );
                delete = self.cursor.ui(ui);
                if self.cursor_kept {
                    note(
                        ui,
                        "Some synced usage could not be deleted. It no longer counts, and the next start tries again.",
                    );
                }
            });
        }
        if !next.untracked().contains(&Tool::Amp) {
            card(ui, "Amp usage", |ui| {
                switch_row(ui, "Ask Amp for its threads", &mut next.amp_sync);
                note(
                    ui,
                    "Amp keeps threads in its account and not on this computer. Once an hour, its own program gets them with the sign-in it has, and a copy stays on this computer.",
                );
                self.amp.ui(ui);
            });
        }
        if !next.untracked().contains(&Tool::Antigravity) {
            card(ui, "Antigravity usage", |ui| {
                let switch = "Ask the Antigravity editor for its sessions";
                switch_row(ui, switch, &mut next.antigravity_sync);
                note(
                    ui,
                    "Some sessions of the editor are in files only it can read. While it is open, the scanner asks it for them on this computer and keeps a copy. Nothing goes to the internet. The editor has no official way for this, so an update of it can end it.",
                );
                self.antigravity.ui(ui, &self.base);
            });
        }
        if cfg!(windows) {
            card(ui, "WSL", |ui| {
                switch_row(ui, "Scan tools inside WSL", &mut next.scan_wsl);
                note(
                    ui,
                    "Scans only running WSL distributions and may increase WSL memory use. Leave off if a WSL headless agent already collects these tools to avoid double-counting.",
                );
                self.wsl.ui(ui);
            });
        }
        card(ui, "Data retention", |ui| {
            switch_row(
                ui,
                "Preserve deleted session usage",
                &mut next.preserve_deleted,
            );
            note(
                ui,
                "Keep what sessions used, with their models, projects and costs, after a tool deletes them or you stop tracking it. Daily activity is kept for up to 400 days. The archive stays on this computer.",
            );
            if self.archive_ui(ui) {
                change = Change::ClearArchive;
            }
        });
        card(ui, "Extra sources", |ui| {
            if self.folders_ui(ui) {
                change = Change::Restart;
            }
        });
        // Adding a folder above can load newer settings, which an untouched copy must not replace.
        let before = self.saved.value.clone();
        if next != shown && self.save(|profile| *profile = next) {
            // Whether these are asked is nothing the collector knows.
            let collected = Profile {
                cursor_sync: before.cursor_sync,
                amp_sync: before.amp_sync,
                antigravity_sync: before.antigravity_sync,
                ..self.saved.value.clone()
            };
            if collected != before {
                change = Change::Restart;
            }
        }
        if delete && self.delete_synced() {
            change = Change::Restart;
        }
        if let Some(message) = self.saved.message {
            note(ui, message);
        }
        change
    }

    /// Returns true once clearing the archive is confirmed.
    fn archive_ui(&mut self, ui: &mut Ui) -> bool {
        let retained = if !self.saved.value.preserve_deleted {
            "Preservation paused; retained data is kept".into()
        } else {
            match self.retained {
                None => String::new(),
                Some(0) => "No archived sessions currently retained".into(),
                Some(count) => fill(
                    ui,
                    "Archived sessions currently retained: {count}",
                    &[("count", &count)],
                ),
            }
        };
        if self.clear == Clear::Confirming {
            note(ui, &retained);
            ui.label(
                phrase(ui, "Clear the retained session usage of every set of folders and time zone? This cannot be undone."),
            );
            return ui
                .horizontal(|ui| {
                    if ui.button(phrase(ui, "Cancel")).clicked() {
                        self.clear = Clear::Idle;
                    }
                    ui.button(phrase(ui, "Clear")).clicked()
                })
                .inner;
        }
        let ready = self.clear != Clear::Running;
        if button_row_as(ui, "retained", &retained, "Clear retained data", ready).clicked() {
            self.clear = Clear::Confirming;
        }
        if self.clear == Clear::Failed {
            note(
                ui,
                "Could not clear all retained session data. Some of it may already be deleted.",
            );
        }
        false
    }

    fn folders_ui(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        if self.saved.value.cursor_source == CursorSource::Exports {
            ui.label(phrase(ui, "Cursor account exports"))
                .on_hover_text(self.base.cursor_cache.display().to_string());
        }
        if !self.base.antigravity_cache_ready {
            note(ui, "The Antigravity cache folder could not be registered.");
        }
        note(ui, "Default Codex and Claude folders are always included.");
        menu_with(ui, "Tool", self.tool.name(), |ui| {
            for tool in Tool::ALL
                .into_iter()
                .filter(|&tool| crate::usage::tokscale_inputs::supports_folders(tool))
            {
                ui.selectable_value(&mut self.tool, tool, tool.name());
            }
        });
        let folder_label = ui.label(phrase(ui, "Extra source folder"));
        let hint = phrase(ui, "Full folder path");
        let button = text_width(ui, phrase(ui, "Add folder")) + 28.0;
        // In a narrow window the button goes below the field.
        let below = ui.available_width() - button < 100.0;
        let width = ui.available_width() - if below { 0.0 } else { button };
        let fits = hint_fits(ui, hint, width);
        let layout = if below {
            egui::Layout::top_down(egui::Align::Min)
        } else {
            egui::Layout::left_to_right(egui::Align::Center)
        };
        let size = egui::vec2(ui.available_width(), 0.0);
        ui.allocate_ui_with_layout(size, layout, |ui| {
            ui.add(
                text_edit(&mut self.input)
                    .hint_text(if fits { hint } else { "" })
                    .desired_width(width)
                    .char_limit(4096),
            )
            .labelled_by(folder_label.id);
            if ui
                .add_enabled(
                    !self.input.trim().is_empty(),
                    egui::Button::new(phrase(ui, "Add folder")),
                )
                .clicked()
            {
                match self.add_folder() {
                    Ok(saved) => changed = saved,
                    Err(message) => self.saved.message = Some(message),
                }
            }
        });
        if !fits {
            note(ui, hint);
        }
        let mut remove = None;
        for (tool, folders) in self.extra_roots() {
            ui.label(tool.name());
            for (index, path) in folders.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.small_button(phrase(ui, "Remove")).clicked() {
                        remove = Some((tool, index));
                    }
                    let label = path.display().to_string();
                    ui.add(egui::Label::new(&label).truncate())
                        .on_hover_text(label);
                });
            }
        }
        if let Some((tool, index)) = remove {
            changed |= self.save(|profile| {
                if let Some(folders) = profile.extra_roots.get_mut(&SavedTool::Known(tool)) {
                    folders.remove(index);
                }
                profile.extra_roots.retain(|_, folders| !folders.is_empty());
            });
        }
        changed
    }
}

fn synced_root(base: &Config) -> PathBuf {
    base.state_root().join("cursor-sync")
}

fn synced_folder(base: &Config, number: u32) -> PathBuf {
    synced_root(base).join(number.to_string())
}

/// Removes what a program held open when it was deleted.
fn remove_deleted(base: &Config, current: u32) {
    let folders = std::fs::read_dir(synced_root(base)).into_iter().flatten();
    for folder in folders.flatten() {
        let number = folder
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok());
        if number.is_some_and(|number: u32| number < current) {
            let _ = remove_folder(&folder.path());
        }
    }
}

fn remove_folder(path: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn clean_path(path: &Path) -> Result<PathBuf, &'static str> {
    clean_path_with(path, |path| path.canonicalize())
}

fn clean_path_with(
    path: &Path,
    resolve: impl FnOnce(&Path) -> io::Result<PathBuf>,
) -> Result<PathBuf, &'static str> {
    let value = path.to_str().ok_or("Use a folder path with valid text.")?;
    if !path.is_absolute() || value.len() > 4096 || value.contains(['\0', '\r', '\n']) {
        return Err("Use a folder path with valid text.");
    }
    let absolute = std::path::absolute(path).map_err(|_| "Could not read the folder path.")?;
    // A share can be offline for a while, and this runs while the window opens.
    let resolved = if on_network(&absolute) {
        absolute
    } else {
        resolve(&absolute).unwrap_or(absolute)
    };
    let text = resolved
        .to_str()
        .ok_or("Use a folder path with valid text.")?;
    let path = if let Some(network) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{network}"))
    } else if let Some(local) = text
        .strip_prefix(r"\\?\")
        .filter(|p| Path::new(p).is_absolute())
    {
        PathBuf::from(local)
    } else {
        resolved
    };
    if path
        .to_str()
        .is_none_or(|value| value.len() > 4096 || value.contains(['\0', '\r', '\n']))
    {
        return Err("Use a folder path with valid text.");
    }
    Ok(path)
}

fn on_network(path: &Path) -> bool {
    matches!(path.components().next(), Some(Component::Prefix(prefix))
        if matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..)))
}

fn path_key(path: &Path) -> PathBuf {
    PathBuf::from(path.to_string_lossy().to_lowercase())
}

fn is_covered(
    defaults: &[(Tool, PathBuf)],
    tool: Tool,
    candidate: &Path,
    existing: &[PathBuf],
) -> bool {
    let candidate = path_key(candidate);
    defaults
        .iter()
        .filter(|(owner, _)| *owner == tool)
        .map(|(_, root)| path_key(&clean_path(root).unwrap_or_else(|_| root.clone())))
        .chain(existing.iter().map(|path| path_key(path)))
        .any(|root| candidate.starts_with(root))
}

fn remove_children(folders: &mut Vec<PathBuf>, parent: &Path) {
    let parent = path_key(parent);
    folders.retain(|path| !path_key(path).starts_with(&parent));
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    pub(in crate::windows) use crate::desktop_look::rows::clicked as frame;

    #[cfg(windows)]
    #[test]
    fn network_folders_are_cleaned_without_opening_the_share() {
        for (saved, clean) in [
            (
                r"\\server\share\logs\..\sessions",
                r"\\server\share\sessions",
            ),
            (r"\\?\UNC\server\share\sessions", r"\\server\share\sessions"),
        ] {
            let path = clean_path_with(Path::new(saved), |_| panic!("opened the share"));
            assert_eq!(path.unwrap(), Path::new(clean));
        }
        // A mapped drive still resolves to its share when the folder is added.
        let share = |_: &Path| Ok(PathBuf::from(r"\\?\UNC\server\share\sessions"));
        assert_eq!(
            clean_path_with(Path::new(r"Z:\sessions"), share).unwrap(),
            Path::new(r"\\server\share\sessions")
        );
    }

    #[test]
    fn existing_path_and_its_children_are_covered_only_for_that_tool() {
        let root = if cfg!(windows) { r"C:\" } else { "/" };
        let default = PathBuf::from(root).join("Example/Codex/sessions");
        let extra = PathBuf::from(root).join("Backup/sessions");
        let defaults = [(Tool::Codex, default.clone())];
        let extras = [extra.clone()];
        for path in [
            default.join("2026"),
            extra.clone(),
            if cfg!(windows) {
                PathBuf::from(r"c:\backup\SESSIONS\extra")
            } else {
                extra.join("extra")
            },
        ] {
            assert!(is_covered(&defaults, Tool::Codex, &path, &extras));
            assert!(!is_covered(&defaults, Tool::Claude, &path, &[]));
        }
        let other = PathBuf::from(root).join("Backup/sessions-old");
        let mut folders = vec![extra, other.clone()];
        let parent = if cfg!(windows) {
            r"c:\backup\sessions"
        } else {
            "/Backup/sessions"
        };
        remove_children(&mut folders, Path::new(parent));
        assert_eq!(folders, [other]);
    }

    fn drawn(settings: &mut Settings) -> BTreeMap<String, bool> {
        let root = settings.base.state_root();
        let mut tools = tool_list::Settings::open(&root);
        crate::desktop_look::rows::drawn(|ui| {
            settings.ui(ui, &mut tools, |_| false, |_| Usage::default())
        })
    }

    fn draw(settings: &mut Settings, click: Option<&str>) -> Change {
        let root = settings.base.state_root();
        let mut tools = tool_list::Settings::open(&root);
        frame(click, |ui| {
            settings.ui(ui, &mut tools, |_| true, |_| Usage::default())
        })
    }

    #[test]
    fn defaults_match_the_desktop_app_and_drawing_saves_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(Config::fixture(folder.path()));
        let config = settings.config();
        assert!(config.cadence == Cadence::Live);
        assert_eq!(config.trend_interval, Duration::from_secs(900));
        assert!(config.preserve_deleted && !config.scan_wsl);
        assert_eq!(config.untracked, [Tool::CatPaw].into());
        assert_eq!(draw(&mut settings, None), Change::None);
        assert!(!settings.saved.path.exists());
    }

    #[test]
    fn records_that_could_not_be_read_are_named_until_collection_starts_again() {
        let folder = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(Config::fixture(folder.path()));
        let left_out = settings.base.left_out.clone();
        let named = |settings: &mut Settings| {
            let labels = drawn(settings);
            let has = |text: &str| labels.keys().any(|label| label.contains(text));
            (has(UNREAD), has("Needs review"))
        };
        assert_eq!(named(&mut settings), (false, false));
        left_out.record(&[], [None].into());
        assert_eq!(named(&mut settings), (true, false));
        left_out.record(&[], [Some(Tool::Codex)].into());
        assert_eq!(named(&mut settings), (false, true));
        settings.collector_config();
        assert_eq!(named(&mut settings), (false, false));
    }

    #[test]
    fn one_edit_keeps_every_other_saved_value_after_reopening() {
        let folder = tempfile::tempdir().unwrap();
        let base = Config::fixture(folder.path());
        let path = base.state_root().join("collection.json");
        std::fs::create_dir_all(base.state_root()).unwrap();
        // Written before the trend interval existed.
        std::fs::write(
            &path,
            r#"{"cadence":"every15_minutes","catpaw":true,"scan_wsl":true}"#,
        )
        .unwrap();
        let read = || -> Value { serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap() };
        let mut settings = Settings::open(base.clone());
        assert_eq!(
            draw(&mut settings, Some("Preserve deleted session usage")),
            Change::Restart
        );
        let first = read();
        assert_eq!(
            first,
            serde_json::json!({
                "extra_roots": {}, "cadence": "every15_minutes", "trend_minutes": 15,
                "preserve_deleted": false, "catpaw": true, "scan_wsl": true,
            })
        );
        assert_eq!(
            draw(&mut settings, Some("Preserve deleted session usage")),
            Change::Restart
        );
        let mut second = read();
        assert_eq!(second["preserve_deleted"], true);
        second["preserve_deleted"] = false.into();
        assert_eq!(second, first);

        let reopened = Settings::open(base).config();
        assert!(reopened.scan_wsl && reopened.untracked.is_empty() && reopened.preserve_deleted);
        assert!(reopened.cadence == Cadence::Every15Minutes);
    }

    #[test]
    fn tasks_of_chatgpt_are_only_collected_once_that_is_turned_on() {
        let folder = tempfile::tempdir().unwrap();
        let base = Config::fixture(folder.path());
        let mut settings = Settings::open(base.clone());
        let choice = |settings: &Settings| {
            let choice = settings.config().codex_work;
            (choice.collect, choice.cloud, choice.show)
        };
        assert_eq!(choice(&settings), (false, false, true));
        for (switch, expected) in [
            (
                "Show local Codex Work and cloud task usage",
                (false, false, false),
            ),
            ("Collect local Codex Work usage", (true, false, false)),
            ("Collect Codex cloud usage", (true, true, false)),
            (
                "Show local Codex Work and cloud task usage",
                (true, true, true),
            ),
        ] {
            assert_eq!(draw(&mut settings, Some(switch)), Change::Restart);
            assert_eq!(choice(&settings), expected);
            assert_eq!(choice(&Settings::open(base.clone())), expected);
        }
    }

    #[test]
    fn cursor_has_one_source_and_is_asked_only_with_its_own_switch() {
        let folder = tempfile::tempdir().unwrap();
        let base = Config::fixture(folder.path());
        std::fs::create_dir_all(&base.cursor_cache).unwrap();
        std::fs::write(base.cursor_cache.join("usage.json"), "{}").unwrap();
        let sources = || -> Value {
            let settings = std::fs::read(base.cache.join("settings.json")).unwrap();
            let settings: Value = serde_json::from_slice(&settings).unwrap();
            settings["scanner"]["extraScanPaths"]["cursor"].clone()
        };
        let mut settings = Settings::open(base.clone());
        assert_eq!(settings.collector_config().cursor_cache, base.cursor_cache);
        assert_eq!(sources(), serde_json::json!([base.cursor_cache]));
        let labels = drawn(&mut settings);
        assert!(!labels.contains_key("Ask Cursor for usage"));

        let mut chosen = settings.saved.value.clone();
        chosen.cursor_source = CursorSource::Sync;
        assert!(settings.save(|profile| *profile = chosen));
        let synced = base.state_root().join("cursor-sync").join("0");
        let config = settings.collector_config();
        assert_eq!((&config.cursor_cache, config.cursor_error), (&synced, None));
        assert!(synced.is_dir());
        // The scanner gets this folder instead of the exports, and never both.
        assert_eq!(sources(), serde_json::json!([synced]));
        assert!(!settings.saved.value.cursor_sync);
        // Asking changes nothing that is collected.
        assert_eq!(
            draw(&mut settings, Some("Ask Cursor for usage")),
            Change::None
        );
        assert!(settings.saved.value.cursor_sync);
        let mut settings = Settings::open(base.clone());
        assert!(settings.saved.value.cursor_sync);

        settings.save(|profile| profile.cursor_source = CursorSource::Exports);
        assert_eq!(settings.collector_config().cursor_cache, base.cursor_cache);
        assert_eq!(sources(), serde_json::json!([base.cursor_cache]));
        assert!(synced.is_dir(), "the synced usage stays");
    }

    #[test]
    fn the_scanners_own_folder_counts_instead_of_synced_usage_and_never_with_it() {
        let folder = tempfile::tempdir().unwrap();
        let mut base = Config::fixture(folder.path());
        base.cursor_cache = base.cache.join("cursor-cache");
        let mut settings = Settings::open(base.clone());
        settings.save(|profile| profile.cursor_source = CursorSource::Sync);
        assert_eq!(settings.collector_config().cursor_error, None);
        settings.save(|profile| profile.cursor_source = CursorSource::Exports);
        assert_eq!(settings.collector_config().cursor_error, None);
        let saved = std::fs::read(base.cache.join("settings.json")).unwrap();
        let saved: Value = serde_json::from_slice(&saved).unwrap();
        assert!(saved["scanner"]["extraScanPaths"].get("cursor").is_none());

        // The scanner always reads this folder, so with exports in it Cursor is paused.
        std::fs::create_dir_all(&base.cursor_cache).unwrap();
        std::fs::write(base.cursor_cache.join("usage.json"), "{}").unwrap();
        assert_eq!(settings.collector_config().cursor_error, None);
        settings.save(|profile| profile.cursor_source = CursorSource::Sync);
        assert!(settings.collector_config().cursor_error.is_some());
    }

    #[test]
    fn deleting_synced_usage_asks_first_and_turns_the_sync_off() {
        let folder = tempfile::tempdir().unwrap();
        let base = Config::fixture(folder.path());
        let mut settings = Settings::open(base.clone());
        settings.save(|profile| {
            profile.cursor_source = CursorSource::Sync;
            profile.cursor_sync = true;
        });
        let old = settings.collector_config().cursor_cache;
        std::fs::write(old.join("usage.account-1.json"), "{}").unwrap();
        let click = Some("Delete synced usage");
        assert_eq!(draw(&mut settings, click), Change::None);
        assert_eq!(draw(&mut settings, Some("Cancel")), Change::None);
        assert!(old.join("usage.account-1.json").exists());
        draw(&mut settings, click);
        assert_eq!(draw(&mut settings, Some("Delete")), Change::Restart);
        assert!(!old.exists() && !settings.cursor_kept);
        assert!(!settings.saved.value.cursor_sync);
        // The archive keeps its days for each folder, so none of the old ones come back.
        let next = settings.collector_config().cursor_cache;
        assert_ne!(next, old);
        // What couldn't be deleted goes with the next start.
        std::fs::create_dir_all(&old).unwrap();
        assert_eq!(Settings::open(base).config().cursor_cache, next);
        assert!(!old.exists() && next.is_dir());
    }

    #[test]
    fn a_tool_from_a_newer_version_keeps_the_others_untracked() {
        let folder = tempfile::tempdir().unwrap();
        let base = Config::fixture(folder.path());
        let path = base.state_root().join("collection.json");
        std::fs::create_dir_all(base.state_root()).unwrap();
        let saved = r#"{"untracked":["later","claude"],"extra_roots":{"later":["C:/later"]}}"#;
        std::fs::write(&path, saved).unwrap();
        let mut settings = Settings::open(base.clone());
        assert!(settings.saved.message.is_none());
        let config = settings.config();
        assert!(!config.tracks(Tool::Claude) && config.extra_roots.is_empty());
        assert_eq!(draw(&mut settings, Some("Track Codex")), Change::Restart);
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            saved["untracked"],
            serde_json::json!(["codex", "claude", "later"])
        );
        assert_eq!(
            saved["extra_roots"],
            serde_json::json!({"later": ["C:/later"]})
        );
        assert!(!Settings::open(base).config().tracks(Tool::Claude));
    }

    #[test]
    fn an_unknown_trend_interval_uses_the_default() {
        let folder = tempfile::tempdir().unwrap();
        let base = Config::fixture(folder.path());
        std::fs::create_dir_all(base.state_root()).unwrap();
        let path = base.state_root().join("collection.json");
        for (saved, minutes) in [(7, 15), (60, 60)] {
            std::fs::write(&path, format!(r#"{{"trend_minutes":{saved}}}"#)).unwrap();
            let config = Settings::open(base.clone()).config();
            assert_eq!(config.trend_interval, Duration::from_secs(minutes * 60));
        }
    }

    #[test]
    fn the_first_edit_after_a_failed_read_loads_the_saved_settings() {
        let folder = tempfile::tempdir().unwrap();
        let extra = folder.path().join("extra");
        std::fs::create_dir_all(&extra).unwrap();
        let base = Config::fixture(folder.path());
        std::fs::create_dir_all(base.state_root()).unwrap();
        let path = base.state_root().join("collection.json");
        std::fs::write(&path, r#"{"catpaw":true,"trend_minutes":7}"#).unwrap();
        let saved = std::fs::read(&path).unwrap();
        let locked = crate::platform::testing::shut(&path);
        let mut settings = Settings::open(base);
        assert!(!settings.config().tracks(Tool::CatPaw));
        let click = Some("Preserve deleted session usage");
        assert_eq!(draw(&mut settings, click), Change::None);
        drop(locked);
        settings.input = extra.display().to_string();
        assert_eq!(draw(&mut settings, Some("Add folder")), Change::Restart);
        let config = settings.config();
        assert!(
            config.untracked.is_empty() && config.preserve_deleted && config.extra_roots.is_empty()
        );
        assert_eq!(config.trend_interval, Duration::from_secs(900));
        assert_eq!(std::fs::read(&path).unwrap(), saved);
        // The folder is still typed in, so it can be added now.
        assert_eq!(draw(&mut settings, Some("Add folder")), Change::Restart);
        assert_eq!(settings.config().extra_roots.len(), 1);
        assert!(settings.input.is_empty());
    }

    #[test]
    fn a_failed_save_keeps_the_previous_settings() {
        let folder = tempfile::tempdir().unwrap();
        let base = Config::fixture(folder.path());
        std::fs::create_dir_all(base.state_root().join("collection.json")).unwrap();
        let mut settings = Settings::open(base);
        assert_eq!(
            draw(&mut settings, Some("Preserve deleted session usage")),
            Change::None
        );
        assert!(settings.config().preserve_deleted);
        assert!(settings.saved.message.is_some());
    }

    #[test]
    fn full_scan_and_clearing_wait_for_an_answer() {
        let folder = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(Config::fixture(folder.path()));
        assert_eq!(draw(&mut settings, Some("Start scan")), Change::FullScan);
        assert!(settings.scan == Scan::Running);
        settings.scan_finished(FullScan::HistoryFailed);
        assert!(settings.scan == Scan::Finished(FullScan::HistoryFailed));

        assert_eq!(
            draw(&mut settings, Some("Clear retained data")),
            Change::None
        );
        assert_eq!(draw(&mut settings, Some("Cancel")), Change::None);
        draw(&mut settings, Some("Clear retained data"));
        assert_eq!(draw(&mut settings, Some("Clear")), Change::ClearArchive);
        settings.count_retained(0);
        settings.restarted(true);
        assert!(settings.clear == Clear::Running && settings.scan == Scan::Idle);
        assert!(settings.retained.is_none());
        // Another setting can change before the answer arrives.
        settings.restarted(false);
        assert!(settings.clear == Clear::Running);
        settings.archive_cleared(true);
        assert!(settings.clear == Clear::Idle && settings.retained == Some(0));
        assert!(!settings.saved.path.exists());
    }
}

#[cfg(test)]
mod price_tests {
    use super::Profile;

    #[test]
    fn price_downloads_require_a_saved_choice() {
        let mut old: Profile = serde_json::from_str("{}").unwrap();
        assert!(!old.auto_prices);
        assert!(
            serde_json::to_value(&old)
                .unwrap()
                .get("auto_prices")
                .is_none()
        );
        old.auto_prices = true;
        let saved = serde_json::to_vec(&old).unwrap();
        assert!(
            serde_json::from_slice::<Profile>(&saved)
                .unwrap()
                .auto_prices
        );
    }
}
