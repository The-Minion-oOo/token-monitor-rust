use chrono::NaiveDate;
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// How long to wait after a number of failures in a row. The wait doubles up to 64 times
/// the first one, because a report in an unknown format fails the same way every time.
#[cfg(desktop)]
pub(crate) fn retry_after(first: std::time::Duration, failures: u32) -> std::time::Duration {
    first * (1 << failures.saturating_sub(1).min(6))
}

/// The folders with the logs that Codex and Claude write.
pub(crate) fn transcript_roots(codex_home: &Path, claude_home: &Path) -> [(Tool, PathBuf); 4] {
    [
        (Tool::Codex, codex_home.join("sessions")),
        (Tool::Codex, codex_home.join("archived_sessions")),
        (Tool::Claude, claude_home.join("projects")),
        (Tool::Claude, claude_home.join("transcripts")),
    ]
}

/// The scanner looks for Claude Desktop in these folders of the home on every system.
pub(crate) fn claude_desktop_roots(home: &Path) -> impl Iterator<Item = PathBuf> {
    [
        "Library/Application Support/Claude",
        "AppData/Roaming/Claude",
        ".config/Claude",
    ]
    .into_iter()
    .flat_map(move |app| {
        CLAUDE_DESKTOP_SESSIONS
            .into_iter()
            .chain([
                "IndexedDB/https_claude.ai_0.indexeddb.leveldb",
                "IndexedDB/https_claude.ai_0.indexeddb.blob",
            ])
            .map(move |name| home.join(app).join(name))
    })
}

/// Below these, the scanner reads only the `projects` and `transcripts` of a `.claude` folder.
pub(crate) const CLAUDE_DESKTOP_SESSIONS: [&str; 2] =
    ["local-agent-mode-sessions", "claude-code-sessions"];

/// The settings file of every cc-mirror variant and the transcripts folder it names, which can be
/// anywhere. Variants can be links. Only the settings are opened.
pub(crate) fn cc_mirror_projects(home: &Path) -> impl Iterator<Item = (PathBuf, PathBuf)> {
    use std::{fs, io::Read};
    const VARIANTS: usize = 64;
    const SETTINGS_BYTES: u64 = 64 * 1024;

    let variants = fs::read_dir(home.join(".cc-mirror"))
        .into_iter()
        .flatten()
        .flatten();
    variants.take(VARIANTS).filter_map(move |entry| {
        let variant = entry.path();
        let settings = variant.join("variant.json");
        // A pipe or a device could block the read.
        let known = fs::metadata(&settings).is_ok_and(|meta| meta.is_file());
        let mut text = Vec::new();
        let open = known.then(|| fs::File::open(&settings))?.ok()?;
        open.take(SETTINGS_BYTES).read_to_end(&mut text).ok()?;
        let value: serde_json::Value = serde_json::from_slice(&text).ok()?;
        let named = value["configDir"].as_str().unwrap_or_default().trim();
        let config = match named.strip_prefix("~/") {
            Some(rest) => home.join(rest),
            None if named.is_empty() => variant.join("config"),
            None => variant.join(named),
        };
        Some((settings, config.join("projects")))
    })
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "lowercase")]
pub enum Tool {
    Codex,
    Claude,
    OpenCode,
    Hermes,
    Goose,
    Cursor,
    Copilot,
    Cline,
    Kilo,
    Zed,
    Kiro,
    Antigravity,
    Gemini,
    Amp,
    Droid,
    Kimi,
    Qwen,
    Grok,
    Pi,
    Omp,
    Senpi,
    OpenClaw,
    CherryStudio,
    LmStudio,
    Mimo,
    Muse,
    Unsloth,
    CodeBuddy,
    WorkBuddy,
    Qoder,
    QoderCn,
    Proma,
    CatPaw,
    Zcode,
    CommandCode,
    Reasonix,
    Dsh,
    Devin,
    Fx,
    Mcode,
    Mistral,
    #[serde(rename = "prime-agent")]
    PrimeAgent,
    Jcode,
    Junie,
    OpenCodeReview,
    Raven,
    Augment,
}

pub type ByTool<T> = [T; Tool::ALL.len()];

pub fn empty_tool_counts<T: Default>() -> ByTool<T> {
    std::array::from_fn(|_| T::default())
}

#[cfg(all(test, desktop))]
pub(crate) fn core_counts<T: Copy + Default>(codex: T, claude: T) -> ByTool<T> {
    let mut counts = empty_tool_counts();
    counts[Tool::Codex.index()] = codex;
    counts[Tool::Claude.index()] = claude;
    counts
}

impl Tool {
    pub const ALL: [Self; 47] = [
        Self::Codex,
        Self::Claude,
        Self::OpenCode,
        Self::Hermes,
        Self::Goose,
        Self::Cursor,
        Self::Copilot,
        Self::Cline,
        Self::Kilo,
        Self::Zed,
        Self::Kiro,
        Self::Antigravity,
        Self::Gemini,
        Self::Amp,
        Self::Droid,
        Self::Kimi,
        Self::Qwen,
        Self::Grok,
        Self::Pi,
        Self::Omp,
        Self::Senpi,
        Self::OpenClaw,
        Self::CherryStudio,
        Self::LmStudio,
        Self::Mimo,
        Self::Muse,
        Self::Unsloth,
        Self::CodeBuddy,
        Self::WorkBuddy,
        Self::Qoder,
        Self::QoderCn,
        Self::Proma,
        Self::CatPaw,
        Self::Zcode,
        Self::CommandCode,
        Self::Reasonix,
        Self::Dsh,
        Self::Devin,
        Self::Fx,
        Self::Mcode,
        Self::Mistral,
        Self::PrimeAgent,
        Self::Jcode,
        Self::Junie,
        Self::OpenCodeReview,
        Self::Raven,
        Self::Augment,
    ];

    pub const fn index(self) -> usize {
        self as usize
    }

    #[cfg(desktop)]
    pub fn is_core(self) -> bool {
        matches!(self, Self::Codex | Self::Claude)
    }

    /// Whether the transcript says if a session is running.
    #[cfg(desktop)]
    pub(crate) fn records_activity(self) -> bool {
        self.is_core() || self.is_buddy()
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::OpenCode => "opencode",
            Self::Hermes => "hermes",
            Self::Goose => "goose",
            Self::Cursor => "cursor",
            Self::Copilot => "copilot",
            Self::Cline => "cline",
            Self::Kilo => "kilo",
            Self::Zed => "zed",
            Self::Kiro => "kiro",
            Self::Antigravity => "antigravity",
            Self::Gemini => "gemini",
            Self::Amp => "amp",
            Self::Droid => "droid",
            Self::Kimi => "kimi",
            Self::Qwen => "qwen",
            Self::Grok => "grok",
            Self::Pi => "pi",
            Self::Omp => "omp",
            Self::Senpi => "senpi",
            Self::OpenClaw => "openclaw",
            Self::CherryStudio => "cherrystudio",
            Self::LmStudio => "lmstudio",
            Self::Mimo => "mimo",
            Self::Muse => "muse",
            Self::Unsloth => "unsloth",
            Self::CodeBuddy => "codebuddy",
            Self::WorkBuddy => "workbuddy",
            Self::Qoder => "qoder",
            Self::QoderCn => "qodercn",
            Self::Proma => "proma",
            Self::CatPaw => "catpaw",
            Self::Zcode => "zcode",
            Self::CommandCode => "commandcode",
            Self::Reasonix => "reasonix",
            Self::Dsh => "dsh",
            Self::Devin => "devin",
            Self::Fx => "fx",
            Self::Mcode => "mcode",
            Self::Mistral => "mistral",
            Self::PrimeAgent => "prime-agent",
            Self::Jcode => "jcode",
            Self::Junie => "junie",
            Self::OpenCodeReview => "opencodereview",
            Self::Raven => "raven",
            Self::Augment => "augment",
        }
    }

    pub(crate) fn scanner_id(self) -> &'static str {
        match self {
            Self::Mimo => "micode",
            Self::Devin => "devin-cli",
            Self::Mistral => "vibe",
            _ => self.id(),
        }
    }

    /// What a search looks through. It still finds the name a tool had in earlier versions.
    #[cfg(desktop)]
    pub fn search_name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            _ => self.name(),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude",
            Self::OpenCode => "OpenCode",
            Self::Hermes => "Hermes Agent",
            Self::Goose => "Goose",
            Self::Cursor => "Cursor",
            Self::Copilot => "GitHub Copilot",
            Self::Cline => "Cline",
            Self::Kilo => "Kilo",
            Self::Zed => "Zed",
            Self::Kiro => "Kiro",
            Self::Antigravity => "Antigravity",
            Self::Gemini => "Gemini CLI",
            Self::Amp => "Amp",
            Self::Droid => "Factory Droid",
            Self::Kimi => "Kimi",
            Self::Qwen => "Qwen",
            Self::Grok => "Grok Build",
            Self::Pi => "Pi",
            Self::Omp => "Oh My Pi",
            Self::Senpi => "OmO Native",
            Self::OpenClaw => "OpenClaw",
            Self::CherryStudio => "Cherry Studio",
            Self::LmStudio => "LM Studio",
            Self::Mimo => "Xiaomi MiMo",
            Self::Muse => "Muse Code",
            Self::Unsloth => "Unsloth",
            Self::CodeBuddy => "CodeBuddy",
            Self::WorkBuddy => "WorkBuddy",
            Self::Qoder => "Qoder",
            Self::QoderCn => "Qoder CN",
            Self::Proma => "Proma",
            Self::CatPaw => "CatPaw",
            Self::Zcode => "ZCode",
            Self::CommandCode => "Command Code",
            Self::Reasonix => "Reasonix",
            Self::Dsh => "DeepSeek Harness",
            Self::Devin => "Devin",
            Self::Fx => "fx",
            Self::Mcode => "MiniMax Code",
            Self::Mistral => "Mistral Vibe",
            Self::PrimeAgent => "Prime Agent",
            Self::Jcode => "Jcode",
            Self::Junie => "Junie",
            Self::OpenCodeReview => "OpenCodeReview",
            Self::Raven => "Raven",
            Self::Augment => "Augment Code",
        }
    }

    pub(crate) fn additive_reasoning(self) -> bool {
        matches!(
            self,
            Self::Codex
                | Self::OpenCode
                | Self::Hermes
                | Self::Copilot
                | Self::Antigravity
                | Self::Gemini
                | Self::Droid
                | Self::Qwen
                | Self::Grok
                | Self::OpenClaw
                | Self::CherryStudio
                | Self::LmStudio
                | Self::Muse
                | Self::Unsloth
                | Self::CodeBuddy
                | Self::WorkBuddy
                | Self::Qoder
                | Self::QoderCn
                | Self::Zcode
                | Self::Reasonix
                | Self::Dsh
                | Self::Mcode
                | Self::Mistral
                | Self::Jcode
                | Self::Junie
                | Self::Raven
        )
    }

    #[cfg(desktop)]
    pub(crate) fn uses_pi_transcript(self) -> bool {
        matches!(self, Self::Pi | Self::Omp | Self::Senpi)
    }

    pub(crate) fn is_buddy(self) -> bool {
        matches!(self, Self::CodeBuddy | Self::WorkBuddy)
    }

    pub(crate) fn model_label(self, model: &str) -> &str {
        let trimmed = model.trim();
        if self == Self::Cursor
            && (trimmed.eq_ignore_ascii_case("auto") || trimmed.eq_ignore_ascii_case("default"))
        {
            "cursor-auto"
        } else if self == Self::Reasonix {
            // Its log names the service before the model.
            let own = ["deepseek/", "deepseek-flash/"].into_iter();
            let mut names = own.filter_map(|service| trimmed.strip_prefix(service));
            names.next().unwrap_or(model)
        } else {
            model
        }
    }

    pub(crate) fn shared_model(self, model: &str) -> Cow<'_, str> {
        let label = canonical_model_label(self.model_label(model));
        if self != Self::Antigravity {
            return label;
        }
        let alias = match label.as_ref() {
            "gemini-flash-worker-agy"
            | "model_placeholder_m669"
            | "model_placeholder_m525"
            | "model_placeholder_m526"
            | "model_placeholder_m527"
            | "model_placeholder_m528" => "gemini-4-hydrogen",
            "gemini-pro-orchestrator-neon"
            | "model_placeholder_m537"
            | "model_placeholder_m532"
            | "model_placeholder_m533"
            | "model_placeholder_m534"
            | "model_placeholder_m535" => "gemini-4-neon",
            "gemini-pro-orchestrator-g1-pro"
            | "gemini-pro-orchestrator-argon"
            | "model_placeholder_m668"
            | "model_placeholder_m681"
            | "model_placeholder_m417"
            | "model_placeholder_m418"
            | "model_placeholder_m419" => "gemini-4-argon",
            "gemini-pro-orchestrator"
            | "model_placeholder_m667"
            | "model_placeholder_m427"
            | "model_placeholder_m437"
            | "model_placeholder_m438" => "gemini-4-carbon",
            _ => return label,
        };
        Cow::Borrowed(alias)
    }

    #[cfg(desktop)]
    pub(crate) fn local_model(self, model: String) -> String {
        let label = self.shared_model(&model);
        if label == model {
            model
        } else {
            label.into_owned()
        }
    }
}

/// A row of a scanner report.
pub(crate) trait Row {
    /// Whether numbers that could be read can also be right.
    fn is_valid(&self) -> bool {
        true
    }
}

/// The rows of one list. One that can't be read or can't be right is left out alone.
#[cfg_attr(desktop, derive(Clone))]
pub(crate) struct Rows<T> {
    rows: Vec<T>,
    /// The tools of the rows that were left out, or `None` for a row that doesn't name one.
    left_out: BTreeSet<Option<Tool>>,
}

#[cfg(desktop)]
impl<T: Serialize> Serialize for Rows<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.rows.serialize(serializer)
    }
}

impl<T> Default for Rows<T> {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            left_out: BTreeSet::new(),
        }
    }
}

impl<T> std::ops::Deref for Rows<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        &self.rows
    }
}

impl<T> Rows<T> {
    #[cfg(desktop)]
    pub(crate) fn push_retained(&mut self, row: T) {
        self.rows.push(row);
    }

    #[cfg(desktop)]
    pub(crate) fn retain(&mut self, keep: impl FnMut(&T) -> bool) {
        self.rows.retain(keep);
    }

    /// Puts these rows in place of the ones that aren't kept.
    #[cfg(desktop)]
    pub(crate) fn replace(&mut self, fresh: Self, keep: impl FnMut(&T) -> bool) {
        self.rows.retain(keep);
        self.rows.extend(fresh.rows);
    }

    pub(crate) fn left_out(&self) -> &BTreeSet<Option<Tool>> {
        &self.left_out
    }
}

impl<T> IntoIterator for Rows<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;

    fn into_iter(self) -> Self::IntoIter {
        self.rows.into_iter()
    }
}

impl<'a, T> IntoIterator for &'a Rows<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.rows.iter()
    }
}

impl<'de, T: serde::de::DeserializeOwned + Row> Deserialize<'de> for Rows<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct List<T>(std::marker::PhantomData<T>);
        impl<'de, T: serde::de::DeserializeOwned + Row> serde::de::Visitor<'de> for List<T> {
            type Value = Rows<T>;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a list of rows")
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut list: A,
            ) -> Result<Rows<T>, A::Error> {
                #[derive(Deserialize)]
                struct Named {
                    client: ScannerClient,
                }
                let mut rows = Rows::default();
                while let Some(row) = list.next_element::<Box<RawValue>>()? {
                    match serde_json::from_str::<T>(row.get()) {
                        Ok(row) if row.is_valid() => rows.rows.push(row),
                        _ => {
                            let named = serde_json::from_str::<Named>(row.get());
                            rows.left_out.insert(named.ok().map(|row| row.client.tool));
                        }
                    }
                }
                Ok(rows)
            }
        }
        deserializer.deserialize_seq(List(std::marker::PhantomData))
    }
}

/// The tools whose rows were left out of the last report of each kind.
#[derive(Default)]
pub(crate) struct LeftOut(Mutex<BTreeMap<[OsString; 4], BTreeSet<Option<Tool>>>>);

impl LeftOut {
    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<[OsString; 4], BTreeSet<Option<Tool>>>> {
        self.0.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    /// A kind has no dates and no tools, so a later report takes the place of an earlier one.
    pub(crate) fn record(&self, arguments: &[OsString], tools: BTreeSet<Option<Tool>>) {
        let value = |name: &str| {
            let mut rest = arguments.iter().skip_while(|argument| *argument != name);
            rest.nth(1).cloned().unwrap_or_default()
        };
        let window = value("--window");
        let window = window.to_string_lossy();
        // The home of a WSL copy changes with each copy, but stays in the same folder.
        let home = Path::new(&value("--home")).parent().map(Into::into);
        let kind = [
            arguments.first().cloned().unwrap_or_default(),
            value("--group-by"),
            window.split(':').next().unwrap_or_default().into(),
            home.unwrap_or_default(),
        ];
        if tools.is_empty() {
            self.lock().remove(&kind);
        } else {
            self.lock().insert(kind, tools);
        }
    }

    pub(crate) fn tools(&self) -> BTreeSet<Option<Tool>> {
        self.lock().values().flatten().copied().collect()
    }

    #[cfg(desktop)]
    pub(crate) fn has(&self, tool: Option<Tool>) -> bool {
        self.lock().values().any(|tools| tools.contains(&tool))
    }

    #[cfg(desktop)]
    pub(crate) fn clear(&self) {
        self.lock().clear();
    }
}

/// What a usage report says about itself.
#[derive(Default)]
pub(crate) struct Outline {
    /// An error that the scanner reports as JSON, which can have usage beside it.
    pub(crate) error: bool,
    /// The tools with usage, or `None` when this is no usage report or a part of one.
    pub(crate) tools: Option<BTreeSet<&'static str>>,
    /// The tools with rows that were left out.
    pub(crate) left_out: BTreeSet<Option<Tool>>,
}

impl Outline {
    pub(crate) fn read(json: &[u8]) -> Self {
        #[derive(Deserialize)]
        struct Parts {
            entries: Option<Rows<ScannerRow>>,
            #[serde(default)]
            sessions: Rows<SessionTime>,
            contributions: Option<Rows<Contribution>>,
            windows: Option<BTreeMap<String, Parts>>,
            error: Option<IgnoredAny>,
        }
        fn add(parts: Parts, outline: &mut Outline) {
            outline.error |= parts.error.is_some();
            if parts.windows.is_some() || parts.entries.is_some() || parts.contributions.is_some() {
                outline.tools.get_or_insert_default();
            }
            let days = parts.contributions.unwrap_or_default();
            outline.left_out.extend(&days.left_out);
            if !parts.sessions.is_empty() || !parts.sessions.left_out.is_empty() {
                outline.add(&parts.sessions, |row| row.client);
            }
            for day in days {
                outline.add(&day.clients, |row| row.client);
            }
            if let Some(rows) = parts.entries {
                outline.add(&rows, |row| row.client);
            }
            for window in parts.windows.into_iter().flat_map(BTreeMap::into_values) {
                add(window, outline);
            }
        }
        let mut outline = Self::default();
        if let Ok(parts) = serde_json::from_slice(json) {
            add(parts, &mut outline);
        }
        outline
    }

    pub(crate) fn add<T>(&mut self, rows: &Rows<T>, client: impl Fn(&T) -> ScannerClient) {
        self.left_out.extend(&rows.left_out);
        let tools = self.tools.get_or_insert_default();
        tools.extend(rows.iter().map(|row| client(row).id));
    }
}

/// The tools in the last whole report for each set of arguments.
#[derive(Default)]
pub(crate) struct WholeReports(Mutex<BTreeMap<Vec<OsString>, BTreeSet<&'static str>>>);

impl WholeReports {
    /// Names a report for its next scan. With an open range it goes on after midnight. Otherwise its
    /// dates stay, because a new day or month starts without the tools of the last one.
    fn key(mut arguments: Vec<OsString>) -> Vec<OsString> {
        let undated = |text: &str| {
            let parts = text
                .split(':')
                .filter(|part| part.parse::<NaiveDate>().is_err());
            parts.collect::<Vec<_>>().join(":")
        };
        if arguments
            .iter()
            .any(|argument| argument.as_encoded_bytes().ends_with(b"::"))
        {
            for argument in &mut arguments {
                if let Some(text) = argument.to_str() {
                    *argument = undated(text).into();
                }
            }
        }
        arguments
    }

    pub(crate) fn accept_scan(
        &self,
        arguments: Vec<OsString>,
        outline: Outline,
        ended: bool,
        skipped: &LeftOut,
    ) -> bool {
        let left_out = outline.left_out.clone();
        let accepted = self.accept(arguments.clone(), outline, ended);
        if accepted || !left_out.is_empty() {
            skipped.record(&arguments, left_out);
        }
        accepted
    }

    /// Whether a report counts. The scanner can return a whole one and still end with an error.
    /// Then no tool of the last whole one may be missing, because its logs may only be locked.
    pub(crate) fn accept(&self, arguments: Vec<OsString>, outline: Outline, ended: bool) -> bool {
        let tools = match outline.tools {
            _ if outline.error => return false,
            Some(tools) => tools,
            None => return ended,
        };
        if !outline.left_out.is_empty() && tools.is_empty() {
            return false;
        }
        let arguments = Self::key(arguments);
        let mut known = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
        if !ended {
            let last = known.get(&arguments);
            return last.is_none_or(|last| last.is_subset(&tools));
        }
        if !outline.left_out.is_empty() {
            return true;
        }
        // The arguments hold dates and folders, so they change over time.
        if known.len() >= 64 {
            known.clear();
        }
        known.insert(arguments, tools);
        true
    }
}

pub(crate) const PRICE_CATALOG_FILES: [&str; 3] = [
    "pricing-litellm.json",
    "pricing-openrouter.json",
    "pricing-models-dev.json",
];

pub(crate) const SCANNER_ALIASES: [(&str, Tool); 8] = [
    ("kilocode", Tool::Kilo),
    ("antigravity-cli", Tool::Antigravity),
    ("antigravity-extension", Tool::Antigravity),
    ("micode", Tool::Mimo),
    ("micode-desktop", Tool::Mimo),
    ("devin-cli", Tool::Devin),
    ("devin-desktop", Tool::Devin),
    ("vibe", Tool::Mistral),
];

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct ScannerClient {
    pub(crate) tool: Tool,
    pub(crate) id: &'static str,
}

#[cfg(desktop)]
impl Serialize for ScannerClient {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.id)
    }
}

impl<'de> Deserialize<'de> for ScannerClient {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ClientVisitor;
        impl<'de> serde::de::Visitor<'de> for ClientVisitor {
            type Value = ScannerClient;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a supported scanner client ID")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<ScannerClient, E> {
                if let Some((id, tool)) = SCANNER_ALIASES.into_iter().find(|(id, _)| *id == value) {
                    return Ok(ScannerClient { tool, id });
                }
                let tool = Tool::deserialize(serde::de::value::StrDeserializer::<E>::new(value))?;
                Ok(ScannerClient {
                    tool,
                    id: tool.id(),
                })
            }
        }
        deserializer.deserialize_str(ClientVisitor)
    }
}

#[derive(Clone, Copy, Default, Debug, Deserialize, Serialize, Eq, PartialEq)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub reasoning: u64,
}

impl Tokens {
    pub fn total(self) -> u64 {
        [
            self.input,
            self.output,
            self.cache_read,
            self.cache_write,
            self.reasoning,
        ]
        .into_iter()
        .fold(0, u64::saturating_add)
    }

    pub(crate) fn add(&mut self, other: Self) -> Result<(), &'static str> {
        self.total()
            .checked_add(other.total())
            .ok_or("The scanner returned a token total beyond the supported range.")?;
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
        self.reasoning += other.reasoning;
        Ok(())
    }

    pub(crate) fn checked_sub(self, part: Self) -> Option<Self> {
        Some(Self {
            input: self.input.checked_sub(part.input)?,
            output: self.output.checked_sub(part.output)?,
            cache_read: self.cache_read.checked_sub(part.cache_read)?,
            cache_write: self.cache_write.checked_sub(part.cache_write)?,
            reasoning: self.reasoning.checked_sub(part.reasoning)?,
        })
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ModelReport {
    pub day: NaiveDate,
    pub tools: BTreeMap<Tool, ModelUsage>,
    pub models: BTreeMap<Tool, BTreeMap<String, ModelUsage>>,
    /// The part of the usage that has a duration, or `None` when it wasn't read.
    pub timing: Option<Timing>,
    #[cfg_attr(not(desktop), allow(dead_code))]
    #[serde(skip)]
    pub unsorted: Unsorted,
}

/// What other devices report without one of the tools here. This computer has none of it.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(not(desktop), allow(dead_code))]
pub struct Unsorted {
    /// Models without the tool that used them. The days of a device name both, but not together.
    pub models: BTreeMap<String, ModelUsage>,
    /// The usage of tools that this version doesn't know.
    pub rest: ModelUsage,
    /// A device can report a price for the whole range without prices for each tool.
    pub reported_price: Option<(f64, u128)>,
}

/// Usage with the time it took to generate. Only this usage counts toward a rate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Counters {
    pub timed_tokens: u128,
    pub timed_output_tokens: u128,
    pub total_duration_ms: u128,
}

impl Counters {
    pub fn add(&mut self, other: Self) {
        self.timed_tokens += other.timed_tokens;
        self.timed_output_tokens += other.timed_output_tokens;
        self.total_duration_ms += other.total_duration_ms;
    }

    #[cfg(desktop)]
    pub fn delta(self, previous: Self) -> Option<Self> {
        Some(Self {
            timed_tokens: self.timed_tokens.checked_sub(previous.timed_tokens)?,
            timed_output_tokens: self
                .timed_output_tokens
                .checked_sub(previous.timed_output_tokens)?,
            total_duration_ms: self
                .total_duration_ms
                .checked_sub(previous.total_duration_ms)?,
        })
    }
}

/// The timed part of a report, in all and for each model.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct Timing {
    pub all: Counters,
    pub models: BTreeMap<String, Counters>,
}

impl Timing {
    pub(crate) fn add(&mut self, model: &str, timed: Counters) {
        self.all.add(timed);
        self.models.entry(model.to_owned()).or_default().add(timed);
    }
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Performance {
    pub(crate) timed_tokens: Option<u64>,
    pub(crate) timed_output_tokens: Option<u64>,
    pub(crate) timed_reasoning_tokens: Option<u64>,
    pub(crate) total_duration_ms: Option<u64>,
}

impl Performance {
    pub(crate) fn counters(&self, tool: Tool, tokens: Tokens) -> Option<Counters> {
        let duration = self.total_duration_ms.filter(|duration| *duration > 0)?;
        let timed = self.timed_tokens?;
        let reasoning = if tool.additive_reasoning() {
            self.timed_reasoning_tokens.unwrap_or(0)
        } else {
            0
        };
        let output = self.timed_output_tokens?.saturating_add(reasoning);
        Some(Counters {
            timed_tokens: timed.into(),
            timed_output_tokens: output
                .min(timed)
                .min(tokens.output.saturating_add(tokens.reasoning))
                .into(),
            total_duration_ms: duration.into(),
        })
    }
}

#[cfg(desktop)]
impl ModelReport {
    pub fn tool_totals(&self) -> ByTool<u128> {
        Tool::ALL.map(|tool| {
            self.tools
                .get(&tool)
                .map_or(0, |row| u128::from(row.tokens.total()))
        })
    }

    pub fn total_tokens(&self) -> u128 {
        let tools = self.tool_totals().into_iter().sum::<u128>();
        tools + u128::from(self.unsorted.rest.tokens.total())
    }

    pub fn pricing_totals(&self) -> (f64, u128) {
        if let Some(price) = self.unsorted.reported_price {
            return price;
        }
        let rows = self.tools.values().chain([&self.unsorted.rest]);
        rows.fold((0.0, 0), |(cost, unpriced), row| {
            (
                cost + row.cost_usd,
                unpriced + u128::from(row.unpriced_tokens),
            )
        })
    }
}

#[derive(Clone, Copy, Default, Debug, Deserialize, PartialEq, Serialize)]
pub struct ModelUsage {
    pub tokens: Tokens,
    pub cost_usd: f64,
    pub unpriced_tokens: u64,
}

impl ModelUsage {
    pub fn add(&mut self, row: Self) -> Result<(), &'static str> {
        let mut combined = *self;
        combined.tokens.add(row.tokens)?;
        add_cost(&mut combined.cost_usd, row.cost_usd)?;
        combined.unpriced_tokens = self
            .unpriced_tokens
            .checked_add(row.unpriced_tokens)
            .filter(|&n| n <= combined.tokens.total())
            .ok_or("Invalid unpriced token total.")?;
        *self = combined;
        Ok(())
    }
}

#[cfg(desktop)]
pub(crate) fn known_cost(cost: f64, tokens: u128, unpriced: u128) -> bool {
    cost.is_finite() && cost >= 0.0 && (cost > 0.0 || unpriced == 0 || unpriced < tokens)
}

pub const OTHER_MODELS: &str = "Other models";
const MAX_NAMED_MODELS: usize = 128;

/// Groups display and share labels after accounting has used the original keys.
pub(crate) fn canonical_model_label(model: &str) -> Cow<'_, str> {
    let model = model.trim();
    if model.len() > 96 {
        return Cow::Borrowed(OTHER_MODELS);
    }
    if !model.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return Cow::Borrowed(shared_model_label(model));
    }
    let lower = model.to_ascii_lowercase();
    if shared_model_label(&lower) == OTHER_MODELS {
        Cow::Borrowed(OTHER_MODELS)
    } else {
        Cow::Owned(lower)
    }
}

pub(crate) fn shared_model_label(model: &str) -> &str {
    if model == "tools/summaries" {
        return model;
    }
    if model.len() > 96 {
        return OTHER_MODELS;
    }
    // The vendors before the name, as in "minimax/minimax-m3" and "accounts/fireworks/models/glm-5".
    let (vendors, id) = model.rsplit_once('/').unwrap_or(("", model));
    let vendor = |part: &str| {
        let part = part.as_bytes();
        part.len() <= 48
            && part.first().is_some_and(u8::is_ascii_alphanumeric)
            && part
                .iter()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    };
    if model.contains('/') && !vendors.split('/').all(vendor) {
        return OTHER_MODELS;
    }
    // Keep version dots, while excluding filenames, directory components and
    // arbitrary text. The scanner's original ID is used only to match prices.
    let id = if let Some((name, tag)) = id.split_once(':') {
        // Such as "30b", "latest" and "free". Only a version has a dot.
        let sized = tag.as_bytes().first().is_some_and(u8::is_ascii_digit);
        let tagged = !tag.is_empty()
            && tag.bytes().all(|c| {
                c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_') || (sized && c == b'.')
            });
        if name.len() <= 1 || tag.len() > 48 || !tagged {
            return OTHER_MODELS;
        }
        name
    } else {
        id
    };
    let bytes = id.as_bytes();
    if bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
        && bytes.iter().enumerate().all(|(i, &c)| {
            c.is_ascii_alphanumeric()
                || matches!(c, b'-' | b'_')
                || (c == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit))
        })
        && !id.eq_ignore_ascii_case("constructor")
        && !id.eq_ignore_ascii_case("prototype")
    {
        model
    } else {
        OTHER_MODELS
    }
}

fn limit_models(models: &mut BTreeMap<String, ModelUsage>) -> Result<(), &'static str> {
    if models.len() <= MAX_NAMED_MODELS {
        return Ok(());
    }
    let mut ranked: Vec<_> = models
        .iter()
        .filter(|(id, _)| id.as_str() != OTHER_MODELS)
        .map(|(id, usage)| (std::cmp::Reverse(usage.tokens.total()), id.clone()))
        .collect();
    ranked.sort_unstable();
    for (_, id) in ranked.into_iter().skip(MAX_NAMED_MODELS) {
        let usage = models.remove(&id).expect("ranked model exists");
        models
            .entry(OTHER_MODELS.to_owned())
            .or_default()
            .add(usage)?;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScannerModelReport {
    pub(crate) group_by: String,
    pub(crate) entries: Rows<ScannerRow>,
    #[cfg(desktop)]
    #[serde(default)]
    pub(crate) retained_partial: bool,
}

/// The usage of one model, session or workspace, as the report groups it.
#[derive(Deserialize)]
#[cfg_attr(desktop, derive(Clone, Serialize))]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScannerRow {
    pub(crate) client: ScannerClient,
    pub(crate) session_id: Option<String>,
    pub(crate) model: String,
    #[cfg(desktop)]
    pub(crate) workspace_key: Option<String>,
    input: i64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    #[serde(default)]
    reasoning: u64,
    pub(crate) performance: Option<Performance>,
    pub(crate) cost: Option<f64>,
    #[serde(default, deserialize_with = "optional_counter")]
    pub(crate) message_count: Option<u64>,
}

impl ScannerRow {
    #[cfg(desktop)]
    pub(crate) fn retained(
        tool: Tool,
        session_id: Option<String>,
        model: String,
        workspace_key: Option<String>,
        tokens: Tokens,
        cost: f64,
        messages: u64,
    ) -> Self {
        Self {
            client: ScannerClient {
                id: tool.id(),
                tool,
            },
            session_id,
            model,
            workspace_key,
            input: i64::try_from(tokens.input).unwrap_or(i64::MAX),
            output: tokens.output,
            cache_read: tokens.cache_read,
            cache_write: tokens.cache_write,
            reasoning: tokens.reasoning,
            performance: None,
            cost: Some(cost),
            message_count: Some(messages),
        }
    }

    pub(crate) fn reported_tokens(&self) -> ScannerTokens {
        ScannerTokens {
            input: self.input,
            output: self.output,
            cache_read: self.cache_read,
            cache_write: self.cache_write,
            reasoning: self.reasoning,
        }
    }

    pub(crate) fn tokens(&self) -> Result<Tokens, &'static str> {
        self.reported_tokens().counts(self.client.tool)
    }

    pub(crate) fn timed(&self, tokens: Tokens) -> Option<Counters> {
        self.performance
            .as_ref()?
            .counters(self.client.tool, tokens)
    }
}

impl Row for ScannerRow {
    fn is_valid(&self) -> bool {
        self.tokens().is_ok() && self.cost.is_none_or(|cost| cost >= 0.0)
    }
}

/// When a session was used, and what its log says about it.
#[derive(Deserialize)]
#[cfg_attr(desktop, derive(Clone, Serialize))]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionTime {
    pub(crate) client: ScannerClient,
    pub(crate) session_id: String,
    #[cfg(desktop)]
    pub(crate) first_active_ms: Option<i64>,
    pub(crate) last_active_ms: Option<i64>,
    #[cfg(desktop)]
    #[cfg_attr(desktop, serde(skip_serializing))]
    pub(crate) title: Option<String>,
    #[cfg(desktop)]
    pub(crate) parent_session_id: Option<String>,
    #[cfg(desktop)]
    #[serde(skip)]
    pub(crate) kept: bool,
}

impl Row for SessionTime {}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScannerTokens {
    pub(crate) input: i64,
    pub(crate) output: u64,
    pub(crate) cache_read: u64,
    pub(crate) cache_write: u64,
    pub(crate) reasoning: u64,
}

impl ScannerTokens {
    pub(crate) fn counts(self, tool: Tool) -> Result<Tokens, &'static str> {
        let mut cache_read = self.cache_read;
        if self.input < 0 {
            // Buddy can report more cached tokens than inclusive prompt
            // tokens. Keep its total while exposing unsigned components.
            cache_read = tool
                .is_buddy()
                .then(|| cache_read.checked_sub(self.input.unsigned_abs()))
                .flatten()
                .ok_or("The scanner returned invalid input tokens.")?;
        }
        let tokens = Tokens {
            input: self.input.max(0) as u64,
            output: self.output,
            cache_read,
            cache_write: self.cache_write,
            reasoning: if tool.additive_reasoning() {
                self.reasoning
            } else {
                0
            },
        };
        [
            tokens.input,
            tokens.output,
            tokens.cache_read,
            tokens.cache_write,
            tokens.reasoning,
        ]
        .into_iter()
        .try_fold(0u64, u64::checked_add)
        .ok_or("The model token total is too large.")?;
        Ok(tokens)
    }
}

#[derive(Deserialize)]
pub(crate) struct Graph {
    pub(crate) contributions: Rows<Contribution>,
    #[serde(default, rename = "timeMetrics")]
    pub(crate) time_metrics: serde_json::Value,
}

impl Graph {
    pub(crate) fn partial(&self) -> bool {
        !self.contributions.left_out().is_empty()
            || self
                .contributions
                .iter()
                .any(|day| !day.clients.left_out().is_empty())
    }

    pub(crate) fn reported_active_ms(&self) -> Option<u64> {
        self.time_metrics["totalActiveTimeMs"].as_u64()
    }

    pub(crate) fn omitted_daily_active_ms(&self) -> Option<u64> {
        let total = self.reported_active_ms()?;
        let daily = self
            .contributions
            .iter()
            .try_fold(0_u64, |sum, row| match row.active_ms {
                Some(Some(duration)) => sum.checked_add(duration),
                Some(None) => None,
                None => Some(sum),
            });
        (daily == Some(total)).then_some(0)
    }
}

#[derive(Deserialize)]
pub(crate) struct Contribution {
    pub(crate) date: NaiveDate,
    pub(crate) clients: Rows<GraphRow>,
    // Tokscale omits dates with no measured interval. Explicit invalid values
    // cannot be treated like omissions, even if the whole-graph total is present.
    #[serde(
        default,
        rename = "activeTimeMs",
        deserialize_with = "present_graph_counter"
    )]
    active_ms: Option<Option<u64>>,
}

impl Row for Contribution {}

impl Contribution {
    pub(crate) fn active_ms(&self, omitted: Option<u64>) -> Option<u64> {
        self.active_ms.unwrap_or(omitted)
    }
}

fn present_graph_counter<'de, D>(deserializer: D) -> Result<Option<Option<u64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    optional_counter(deserializer).map(Some)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphRow {
    pub(crate) client: ScannerClient,
    pub(crate) model_id: String,
    pub(crate) tokens: ScannerTokens,
    pub(crate) cost: f64,
    pub(crate) cost_provenance: Option<Provenance>,
    #[serde(default, deserialize_with = "optional_counter")]
    pub(crate) messages: Option<u64>,
}

impl Row for GraphRow {
    fn is_valid(&self) -> bool {
        self.tokens.counts(self.client.tool).is_ok() && self.cost >= 0.0
    }
}

impl GraphRow {
    /// A mixed cost is partly reported and partly estimated, or lacks the price of a part. What
    /// it says was spent all the same.
    pub(crate) fn known_cost(&self) -> Option<f64> {
        let kind = self.cost_provenance.as_ref();
        match kind.map(|value| value.kind.as_str()) {
            Some("providerReported" | "estimated") => Some(self.cost),
            Some("mixed") if self.cost > 0.0 => Some(self.cost),
            _ => None,
        }
    }

    /// The tokens and verified cost of this row.
    pub(crate) fn usage(&self) -> Result<ModelUsage, &'static str> {
        let tokens = self.tokens.counts(self.client.tool)?;
        let cost = self.known_cost();
        Ok(ModelUsage {
            tokens,
            cost_usd: cost.unwrap_or(0.0),
            unpriced_tokens: cost.map_or(tokens.total(), |_| 0),
        })
    }
}

pub(crate) fn optional_counter<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(serde_json::Value::deserialize(deserializer)?.as_u64())
}

#[derive(Deserialize)]
pub(crate) struct Provenance {
    pub(crate) kind: String,
}

pub(crate) fn add_cost(current: &mut f64, cost: f64) -> Result<(), &'static str> {
    let sum = *current + cost;
    if !sum.is_finite() || cost < 0.0 {
        return Err("The scanner returned an invalid model cost.");
    }
    *current = sum;
    Ok(())
}

#[derive(Default)]
struct ModelCosts {
    tokens: Tokens,
    reported_cost: f64,
    estimated_cost: f64,
    unavailable_tokens: u64,
}

#[cfg(desktop)]
pub(crate) fn read_model_report<'a>(
    report: ScannerModelReport,
    dates: impl Iterator<Item = &'a Contribution>,
    day: NaiveDate,
) -> Result<ModelReport, &'static str> {
    read_model_report_inner(report, dates, day, false).map(|(report, _)| report)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum GraphCoverage {
    Matched,
    /// Every graph row fits within the corresponding unredacted client and model totals.
    DatedSubset,
    Unmatched,
}

pub(crate) fn read_model_report_with_coverage<'a>(
    report: ScannerModelReport,
    dates: impl Iterator<Item = &'a Contribution>,
    day: NaiveDate,
) -> Result<(ModelReport, GraphCoverage), &'static str> {
    read_model_report_inner(report, dates, day, false)
}

#[cfg(desktop)]
pub(crate) fn read_matched_model_report<'a>(
    report: ScannerModelReport,
    dates: impl Iterator<Item = &'a Contribution>,
    day: NaiveDate,
) -> Result<ModelReport, &'static str> {
    read_model_report_inner(report, dates, day, true).map(|(report, _)| report)
}

fn read_model_report_inner<'a>(
    report: ScannerModelReport,
    dates: impl Iterator<Item = &'a Contribution>,
    day: NaiveDate,
    require_match: bool,
) -> Result<(ModelReport, GraphCoverage), &'static str> {
    if report.group_by != "client,model" {
        return Err("The scanner did not return usage by model.");
    }
    let mut prices = BTreeMap::<_, ModelCosts>::new();
    for row in dates.flat_map(|day| &day.clients) {
        let costs = prices
            .entry((row.client, row.model_id.clone()))
            .or_default();
        let tokens = row.tokens.counts(row.client.tool)?;
        costs.tokens.add(tokens)?;
        add_cost(&mut costs.reported_cost, row.cost)?;
        // Mixed contributions do not split unknown from priced usage.
        if let Some(cost) = row.known_cost() {
            add_cost(&mut costs.estimated_cost, cost)?;
        } else {
            costs.unavailable_tokens += tokens.total();
        }
    }
    let mut tools = BTreeMap::<Tool, ModelUsage>::new();
    let mut models = BTreeMap::<Tool, BTreeMap<String, ModelUsage>>::new();
    let mut total = Tokens::default();
    let mut total_cost = 0.0;
    let mut graph_matches = true;
    let mut dated_subset = true;
    let mut timing = Timing::default();
    for row in report.entries {
        let tool = row.client.tool;
        let tokens = row.tokens()?;
        let label = tool.shared_model(&row.model).into_owned();
        if let Some(timed) = row.timed(tokens) {
            timing.add(&label, timed);
        }
        total.add(tokens)?;
        let cost = row.cost.unwrap_or(0.0);
        add_cost(&mut total_cost, cost)?;
        // Only align graphs that reproduce this model report. Undated
        // usage and concurrent rewrites can make a dated graph incomplete.
        let graph_price = prices.remove(&(row.client, row.model));
        let covered = graph_price.as_ref().filter(|m| {
            m.tokens == tokens
                && (m.reported_cost - cost).abs() <= 1e-10 * cost.max(m.reported_cost)
        });
        if covered.is_none() && (graph_price.is_some() || tokens.total() != 0 || cost != 0.0) {
            if require_match {
                return Err("Model details do not match the dated usage graph.");
            }
            graph_matches = false;
            dated_subset &= graph_price
                .as_ref()
                .is_none_or(|graph| tokens.checked_sub(graph.tokens).is_some());
        }
        let (cost_usd, unpriced_tokens) = match covered {
            Some(model) if model.unavailable_tokens == 0 => (cost, 0),
            Some(model) => (model.estimated_cost, model.unavailable_tokens),
            None => (0.0, tokens.total()),
        };
        let usage = ModelUsage {
            tokens,
            cost_usd,
            unpriced_tokens,
        };
        tools.entry(tool).or_default().add(usage)?;
        models
            .entry(tool)
            .or_default()
            .entry(label)
            .or_default()
            .add(usage)?;
    }
    if prices
        .values()
        .any(|cost| cost.tokens.total() != 0 || cost.reported_cost != 0.0)
    {
        if require_match {
            return Err("The dated usage graph has extra model rows.");
        }
        graph_matches = false;
    }
    for rows in models.values_mut() {
        limit_models(rows)?;
    }
    let timing = Some(timing);
    let report = ModelReport {
        unsorted: Default::default(),
        day,
        tools,
        models,
        timing,
    };
    let coverage = if graph_matches {
        GraphCoverage::Matched
    } else if dated_subset && prices.is_empty() {
        GraphCoverage::DatedSubset
    } else {
        GraphCoverage::Unmatched
    };
    Ok((report, coverage))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WindowBatch<R> {
    #[cfg(desktop)]
    pub(crate) error: Option<IgnoredAny>,
    pub(crate) schema_version: u8,
    pub(crate) windows: BTreeMap<String, R>,
}
