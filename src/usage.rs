mod agent_sources;
mod amp_cache;
mod source_paths;
pub(crate) mod wsl;

use crate::collection::Cadence;
use crate::history::{self, DailyTotal, History, Store};
use crate::live_rate::{Counters, ModelCounters};
use crate::projects::{Project, ProjectRange, ProjectReport};
use crate::session_history::SessionIndex;
use crate::transcripts::{self, TitleCache, Transcript, Turns};
use crate::tray_quota::{self, Observation};
use chrono::{Datelike, Local, NaiveDate, Utc};
use notify::event::{CreateKind, ModifyKind, RemoveKind};
use notify::{EventKind, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::os::windows::{ffi::OsStrExt, process::CommandExt};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub(crate) use agent_sources::pi_header;
pub(crate) use source_paths::{codebuddy_extension_roots, dsh_sessions, reasonix_state};

const DEBOUNCE: Duration = Duration::from_millis(1500);
const MAX_DEBOUNCE: Duration = Duration::from_secs(5);
const CLOCK_CHECK: Duration = Duration::from_secs(30);
const RETRY: Duration = Duration::from_secs(10);
const HISTORY_QUIET: Duration = Duration::from_secs(3);
const HISTORY_RETRY: Duration = Duration::from_secs(30);
const SCAN_TIMEOUT: Duration = Duration::from_secs(30);
const REPORT_LIMIT: u64 = 24 * 1024 * 1024;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const SESSION_GROUP: &str = "client,session,model";
const SESSION_WORKSPACE_GROUP: &str = "client,workspace,session,model";

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, Ord, PartialEq, PartialOrd)]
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
}

pub type ByTool<T> = [T; Tool::ALL.len()];

pub fn empty_tool_counts<T: Default>() -> ByTool<T> {
    std::array::from_fn(|_| T::default())
}

#[cfg(test)]
pub(crate) fn core_counts<T: Copy + Default>(codex: T, claude: T) -> ByTool<T> {
    let mut counts = empty_tool_counts();
    counts[Tool::Codex.index()] = codex;
    counts[Tool::Claude.index()] = claude;
    counts
}

impl Tool {
    pub const ALL: [Self; 45] = [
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
    ];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub fn is_core(self) -> bool {
        matches!(self, Self::Codex | Self::Claude)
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
        }
    }

    fn scanner_id(self) -> &'static str {
        match self {
            Self::Mimo => "micode",
            Self::Devin => "devin-cli",
            Self::Mistral => "vibe",
            _ => self.id(),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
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
            Self::Mimo => "MiMo",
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
        }
    }

    fn additive_reasoning(self) -> bool {
        matches!(
            self,
            Self::Codex
                | Self::OpenCode
                | Self::Hermes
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
        )
    }

    pub(crate) fn uses_pi_transcript(self) -> bool {
        matches!(self, Self::Pi | Self::Omp | Self::Senpi)
    }

    pub(crate) fn is_buddy(self) -> bool {
        matches!(self, Self::CodeBuddy | Self::WorkBuddy)
    }

    fn model_label(self, model: &str) -> &str {
        let trimmed = model.trim();
        if self == Self::Cursor
            && (trimmed.eq_ignore_ascii_case("auto") || trimmed.eq_ignore_ascii_case("default"))
        {
            "cursor-auto"
        } else {
            model
        }
    }

    fn local_model(self, model: String) -> String {
        let label = self.model_label(&model);
        if label == model {
            model
        } else {
            label.to_owned()
        }
    }
}

const SCANNER_ALIASES: [(&str, Tool); 8] = [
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
struct ScannerClient {
    tool: Tool,
    id: &'static str,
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

fn scanner_tool<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Tool, D::Error> {
    ScannerClient::deserialize(deserializer).map(|client| client.tool)
}

fn scanner_clients(
    cursor_ready: bool,
    antigravity_cache_ready: bool,
    catpaw: bool,
) -> &'static str {
    static CLIENTS: [std::sync::OnceLock<String>; 8] = [const { std::sync::OnceLock::new() }; 8];
    let index = usize::from(cursor_ready)
        + 2 * usize::from(antigravity_cache_ready)
        + 4 * usize::from(catpaw);
    let clients = &CLIENTS[index];
    clients.get_or_init(|| {
        Tool::ALL
            .into_iter()
            .filter(|&tool| cursor_ready || tool != Tool::Cursor)
            .filter(|&tool| antigravity_cache_ready || tool != Tool::Antigravity)
            .filter(|&tool| catpaw || tool != Tool::CatPaw)
            .map(Tool::scanner_id)
            .chain(
                SCANNER_ALIASES
                    .into_iter()
                    .filter_map(|(id, tool)| (id != tool.scanner_id()).then_some(id)),
            )
            .collect::<Vec<_>>()
            .join(",")
    })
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
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Session {
    pub tool: Tool,
    pub id: String,
    pub last_active_ms: Option<i64>,
    pub tokens: Tokens,
    pub models: BTreeMap<String, Tokens>,
    #[serde(skip)]
    pub projects: BTreeSet<String>,
    #[serde(skip)]
    pub local_cost: SessionCost,
    #[serde(skip)]
    pub native_total: Option<u64>,
}

impl Session {
    pub fn total(&self) -> u64 {
        self.native_total.unwrap_or_else(|| self.tokens.total())
    }

    pub fn usage_available(&self) -> bool {
        self.tool != Tool::Reasonix || self.native_total.is_some()
    }

    pub fn provider_name(&self) -> &'static str {
        if self.tool == Tool::Cursor
            && (self
                .id
                .strip_prefix("sand-subagent-")
                .is_some_and(|suffix| !suffix.is_empty())
                || self.models.iter().any(|(name, tokens)| {
                    tokens.total() > 0
                        && name
                            .strip_prefix("grok-bot-")
                            .is_some_and(|suffix| !suffix.is_empty())
                }))
        {
            "Grok Bot"
        } else {
            self.tool.name()
        }
    }
}

#[derive(Debug, Default)]
pub struct SessionCost {
    pub usd: f64,
    pub unpriced: u64,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Snapshot {
    pub day: NaiveDate,
    pub total: u64,
    pub tools: BTreeMap<Tool, Tokens>,
    pub sessions: Vec<Session>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    group_by: String,
    entries: Vec<ReportEntry>,
    #[serde(default)]
    sessions: Vec<SessionTime>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReportEntry {
    #[serde(deserialize_with = "scanner_tool")]
    client: Tool,
    session_id: Option<String>,
    model: String,
    workspace_key: Option<String>,
    workspace_label: Option<String>,
    input: i64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    #[serde(default)]
    reasoning: u64,
    performance: Option<Performance>,
    cost: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Performance {
    timed_tokens: Option<u64>,
    timed_output_tokens: Option<u64>,
    timed_reasoning_tokens: Option<u64>,
    total_duration_ms: Option<u64>,
}

impl Performance {
    fn counters(&self, tool: Tool, tokens: Tokens) -> Option<Counters> {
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionTime {
    #[serde(deserialize_with = "scanner_tool")]
    client: Tool,
    session_id: String,
    last_active_ms: Option<i64>,
    title: Option<String>,
}

impl ReportEntry {
    fn tokens(&self) -> Result<Tokens, &'static str> {
        ScannerTokens {
            input: self.input,
            output: self.output,
            cache_read: self.cache_read,
            cache_write: self.cache_write,
            reasoning: self.reasoning,
        }
        .counts(self.client)
    }
}

fn parse_report(
    bytes: &[u8],
    day: NaiveDate,
    live_rate: bool,
) -> Result<(Snapshot, ModelCounters), &'static str> {
    let report: Report =
        serde_json::from_slice(bytes).map_err(|_| "The scanner returned an unreadable report.")?;
    let mut counters = ModelCounters::new();
    let snapshot = read_usage(
        report,
        day,
        SESSION_GROUP,
        live_rate.then_some(&mut counters),
    )?;
    Ok((snapshot, counters))
}

fn read_usage(
    report: Report,
    day: NaiveDate,
    expected_group: &str,
    mut counters: Option<&mut ModelCounters>,
) -> Result<Snapshot, &'static str> {
    if report.group_by != expected_group {
        return Err("The scanner did not return session usage.");
    }
    let times: BTreeMap<_, _> = report
        .sessions
        .into_iter()
        .map(|time| ((time.client, time.session_id), time.last_active_ms))
        .collect();
    let mut by_session = BTreeMap::new();
    let mut tools: BTreeMap<Tool, Tokens> = BTreeMap::new();
    let mut total = 0_u64;
    for row in report.entries {
        let tokens = row.tokens()?;
        if let Some(counters) = counters.as_deref_mut()
            && let Some(performance) = row
                .performance
                .as_ref()
                .and_then(|value| value.counters(row.client, tokens))
        {
            counters
                .entry((row.client, row.client.model_label(&row.model).to_owned()))
                .or_default()
                .add(performance);
        }
        total = total
            .checked_add(tokens.total())
            .ok_or("The scanner returned a token total beyond the supported range.")?;
        tools.entry(row.client).or_default().add(tokens)?;
        if let Some(id) = row
            .session_id
            .filter(|id| !id.is_empty() && row.client != Tool::Reasonix)
        {
            let key = (row.client, id);
            let session = by_session.entry(key.clone()).or_insert_with(|| Session {
                tool: row.client,
                id: key.1.clone(),
                last_active_ms: times.get(&key).copied().flatten(),
                tokens: Tokens::default(),
                models: BTreeMap::new(),
                projects: BTreeSet::new(),
                local_cost: SessionCost::default(),
                native_total: None,
            });
            session.tokens.add(tokens)?;
            if expected_group == SESSION_WORKSPACE_GROUP {
                // Session reports give the amount but omit pricing provenance for zeroes.
                let priced = row.cost.is_some_and(|cost| {
                    (cost > 0.0 || (cost == 0.0 && row.client == Tool::LmStudio))
                        && add_cost(&mut session.local_cost.usd, cost).is_ok()
                });
                if !priced {
                    session.local_cost.unpriced += tokens.total();
                }
            }
            session
                .models
                .entry(row.client.local_model(row.model))
                .or_default()
                .add(tokens)?;
            if row.workspace_key.is_some()
                && let Some(project) = row.workspace_label.as_deref().and_then(project_label)
            {
                session.projects.insert(project.to_owned());
            }
        }
    }
    let mut sessions: Vec<_> = by_session.into_values().collect();
    sessions.sort_by_key(|session| std::cmp::Reverse(session.last_active_ms));
    Ok(Snapshot {
        day,
        total,
        tools,
        sessions,
    })
}

fn project_label(label: &str) -> Option<&str> {
    let label = label.trim().trim_end_matches(['/', '\\']);
    let name = label.rsplit(['/', '\\']).next()?.trim();
    (!name.is_empty() && !matches!(name, "." | "..") && !name.chars().any(char::is_control))
        .then_some(name)
}

#[derive(Debug)]
pub struct ModelReport {
    pub day: NaiveDate,
    pub tools: BTreeMap<Tool, ModelUsage>,
    pub models: BTreeMap<Tool, BTreeMap<String, ModelUsage>>,
}

pub struct RecentModelReports {
    pub today: ModelReport,
    pub month: ModelReport,
}

impl ModelReport {
    pub fn matches_today(&self, snapshot: &Snapshot) -> bool {
        self.day == snapshot.day
            && Tool::ALL.into_iter().all(|tool| {
                self.tools
                    .get(&tool)
                    .map_or(Tokens::default(), |row| row.tokens)
                    == snapshot.tools.get(&tool).copied().unwrap_or_default()
            })
    }

    pub fn matches_totals(&self, day: NaiveDate, totals: ByTool<u128>) -> bool {
        self.day == day && self.tool_totals() == totals
    }

    pub fn tool_totals(&self) -> ByTool<u128> {
        Tool::ALL.map(|tool| {
            self.tools
                .get(&tool)
                .map_or(0, |row| u128::from(row.tokens.total()))
        })
    }

    pub fn pricing_totals(&self) -> (f64, u128) {
        self.tools.values().fold((0.0, 0), |(cost, unpriced), row| {
            (
                cost + row.cost_usd,
                unpriced + u128::from(row.unpriced_tokens),
            )
        })
    }

    pub fn covers_today(&self, today: &Snapshot) -> bool {
        self.day == today.day
            && today.tools.iter().all(|(tool, tokens)| {
                self.tools.get(tool).map_or(0, |usage| usage.tokens.total()) >= tokens.total()
            })
    }
}

#[derive(Clone, Copy, Default, Debug)]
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

pub const OTHER_MODELS: &str = "Other models";
const MAX_NAMED_MODELS: usize = 128;

pub(crate) fn shared_model_label(model: &str) -> &str {
    if model == "tools/summaries" {
        return model;
    }
    if model.len() > 96 {
        return OTHER_MODELS;
    }
    let id = match model.split_once('/') {
        Some((
            "openai" | "anthropic" | "google" | "meta-llama" | "mistralai" | "deepseek"
            | "deepseek-ai" | "qwen" | "openrouter" | "x-ai" | "nvidia" | "cohere" | "moonshotai"
            | "z-ai" | "amazon" | "cline-pass" | "cline-free",
            id,
        )) => id,
        Some(_) => return OTHER_MODELS,
        None => model,
    };
    // Keep version dots, while excluding filenames, directory components and
    // arbitrary text. The scanner's original ID is used only to match prices.
    let bytes = id.as_bytes();
    if bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
        && bytes.iter().enumerate().all(|(i, &c)| {
            c.is_ascii_alphanumeric()
                || matches!(c, b'-' | b'_')
                || (c == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit))
        })
        && !matches!(id, "constructor" | "prototype")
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
struct ScannerModelReport {
    group_by: String,
    entries: Vec<ScannerModelRow>,
}

#[derive(Deserialize)]
struct ScannerModelRow {
    client: ScannerClient,
    model: String,
    #[serde(flatten)]
    tokens: ScannerTokens,
    cost: f64,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScannerTokens {
    input: i64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    reasoning: u64,
}

impl ScannerTokens {
    fn counts(self, tool: Tool) -> Result<Tokens, &'static str> {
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
struct Graph {
    contributions: Vec<Contribution>,
}

#[derive(Deserialize)]
struct Contribution {
    date: NaiveDate,
    clients: Vec<GraphRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphRow {
    client: ScannerClient,
    model_id: String,
    tokens: ScannerTokens,
    cost: f64,
    cost_provenance: Option<Provenance>,
}

pub type DailyModels = BTreeMap<Tool, BTreeMap<String, u64>>;

pub struct ModelTrends {
    pub through: NaiveDate,
    pub days: BTreeMap<NaiveDate, DailyModels>,
}

#[derive(Deserialize)]
struct Provenance {
    kind: String,
}

fn add_cost(current: &mut f64, cost: f64) -> Result<(), &'static str> {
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

fn parse_lifetime(
    bytes: &[u8],
    graph: Option<&[u8]>,
    day: NaiveDate,
) -> Result<ModelReport, &'static str> {
    let report: ScannerModelReport = serde_json::from_slice(bytes)
        .map_err(|_| "The scanner returned an unreadable All Time report.")?;
    let graph: Option<Graph> = graph
        .map(serde_json::from_slice)
        .transpose()
        .map_err(|_| "The scanner returned an unreadable All Time pricing report.")?;
    read_model_report(report, graph.iter().flat_map(|g| &g.contributions), day)
}

pub fn month_start(day: NaiveDate) -> NaiveDate {
    day.with_day(1)
        .expect("every calendar month has a first day")
}

fn parse_recent_models(
    bytes: &[u8],
    graph: Option<&[u8]>,
    day: NaiveDate,
) -> Result<RecentModelReports, &'static str> {
    let mut batch: WindowBatch<ScannerModelReport> = serde_json::from_slice(bytes)
        .map_err(|_| "The scanner returned unreadable Today and Month model reports.")?;
    if batch.schema_version != 1 || batch.windows.len() != 2 {
        return Err("The scanner returned incomplete model windows.");
    }
    let today = batch
        .windows
        .remove("today")
        .ok_or("The Today model window is missing.")?;
    let month = batch
        .windows
        .remove("month")
        .ok_or("The Month model window is missing.")?;
    let graph: Option<Graph> = graph
        .map(serde_json::from_slice)
        .transpose()
        .map_err(|_| "The scanner returned an unreadable monthly pricing graph.")?;
    let dates = graph.iter().flat_map(|graph| &graph.contributions);
    let first = month_start(day);
    Ok(RecentModelReports {
        today: read_model_report(today, dates.clone().filter(|d| d.date == day), day)?,
        month: read_model_report(
            month,
            dates.filter(|d| first <= d.date && d.date <= day),
            day,
        )?,
    })
}

fn read_model_report<'a>(
    report: ScannerModelReport,
    dates: impl Iterator<Item = &'a Contribution>,
    day: NaiveDate,
) -> Result<ModelReport, &'static str> {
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
        match row.cost_provenance.as_ref().map(|p| p.kind.as_str()) {
            Some("providerReported" | "estimated") => {
                add_cost(&mut costs.estimated_cost, row.cost)?
            }
            _ => costs.unavailable_tokens += tokens.total(),
        }
    }
    let mut tools = BTreeMap::<Tool, ModelUsage>::new();
    let mut models = BTreeMap::<Tool, BTreeMap<String, ModelUsage>>::new();
    let mut total = Tokens::default();
    let mut total_cost = 0.0;
    for row in report.entries {
        let tool = row.client.tool;
        let tokens = row.tokens.counts(tool)?;
        total.add(tokens)?;
        add_cost(&mut total_cost, row.cost)?;
        let label = shared_model_label(tool.model_label(&row.model)).to_owned();
        // Only align graphs that reproduce this model report. Undated
        // usage and concurrent rewrites can make a dated graph incomplete.
        let covered = prices.remove(&(row.client, row.model)).filter(|m| {
            m.tokens == tokens
                && (m.reported_cost - row.cost).abs()
                    <= 1e-10 * row.cost.abs().max(m.reported_cost.abs())
        });
        let (cost_usd, unpriced_tokens) = match covered {
            Some(model) if model.unavailable_tokens == 0 => (row.cost, 0),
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
    for rows in models.values_mut() {
        limit_models(rows)?;
    }
    Ok(ModelReport { day, tools, models })
}

#[derive(Clone)]
pub struct Config {
    pub scanner: PathBuf,
    pub cache: PathBuf,
    pub home: PathBuf,
    pub scanner_home: PathBuf,
    pub codex_home: PathBuf,
    pub claude_home: PathBuf,
    pub cursor_cache: PathBuf,
    pub cursor_error: Option<&'static str>,
    pub antigravity_cache: PathBuf,
    pub antigravity_cache_ready: bool,
    pub amp_exports: PathBuf,
    pub(crate) amp_mirror: Arc<amp_cache::Mirror>,
    pub catpaw: bool,
    pub scan_wsl: bool,
    pub(crate) wsl_sources: Arc<wsl::Sources>,
    pub extra_roots: BTreeMap<Tool, Vec<PathBuf>>,
    pub cadence: Cadence,
    pub preserve_deleted: bool,
}

impl Config {
    pub(crate) fn default_tokscale_config(home: &std::path::Path) -> PathBuf {
        source_paths::roaming_app_data()
            .unwrap_or_else(|| home.join("AppData/Roaming"))
            .join("tokscale")
    }

    fn cursor_ready(&self) -> bool {
        self.cursor_error.is_none() && self.cursor_conflict().is_ok_and(|conflict| !conflict)
    }

    pub(crate) fn uses_private_cursor_cache(&self) -> bool {
        let private = self.cache.join("cursor-cache");
        self.cursor_cache == private
            || (private.is_dir()
                && self
                    .cursor_cache
                    .canonicalize()
                    .is_ok_and(|source| private.canonicalize().is_ok_and(|path| path == source)))
    }

    pub(crate) fn cursor_conflict(&self) -> std::io::Result<bool> {
        let private = self.cache.join("cursor-cache");
        if !private.is_dir() || self.uses_private_cursor_cache() {
            return Ok(false);
        }
        source_paths::has_cursor_exports(private)
    }
    pub fn state_root(&self) -> PathBuf {
        self.cache.with_file_name("usage")
    }

    pub fn default_roots(&self) -> [(Tool, PathBuf); 4] {
        [
            (Tool::Codex, self.codex_home.join("sessions")),
            (Tool::Codex, self.codex_home.join("archived_sessions")),
            (Tool::Claude, self.claude_home.join("projects")),
            (Tool::Claude, self.claude_home.join("transcripts")),
        ]
    }

    pub fn roots(&self) -> impl Iterator<Item = (Tool, PathBuf)> + '_ {
        self.default_roots().into_iter().chain(
            self.extra_roots
                .iter()
                .flat_map(|(&tool, paths)| paths.iter().cloned().map(move |path| (tool, path))),
        )
    }

    pub(crate) fn opencode_databases(&self) -> Vec<PathBuf> {
        source_paths::opencode_databases(&self.scanner_home)
    }

    fn scan_path_env(&self, wsl_paths: impl IntoIterator<Item = (Tool, PathBuf)>) -> String {
        let mut value = self
            .extra_roots
            .iter()
            .flat_map(|(&tool, paths)| {
                paths
                    .iter()
                    .map(move |path| format!("{}:{}", tool.scanner_id(), path.display()))
            })
            .collect::<Vec<_>>()
            .join(",");
        // Win32 environment variable values have a 32,767-character limit.
        let mut units = value.encode_utf16().count();
        for (tool, path) in wsl_paths {
            // The scanner id for Kilo's extension tasks is kilocode.
            let scanner = if tool == Tool::Kilo {
                "kilocode"
            } else {
                tool.scanner_id()
            };
            let entry = format!("{scanner}:{}", path.display());
            let added = entry.encode_utf16().count() + usize::from(!value.is_empty());
            if units + added >= 32_767 {
                break;
            }
            if !value.is_empty() {
                value.push(',');
            }
            value.push_str(&entry);
            units += added;
        }
        value
    }

    fn source_key(&self) -> String {
        let paths: Vec<_> = self
            .default_roots()
            .into_iter()
            .map(|(_, path)| path)
            .chain([self.home.clone(), self.cache.clone()])
            .chain((self.scanner_home != self.home).then(|| self.scanner_home.clone()))
            .map(|path| path.as_os_str().encode_wide().collect::<Vec<_>>())
            .collect();
        if self.scan_wsl {
            serde_json::to_string(&(paths, &self.extra_roots, "wsl"))
                .expect("configured source paths are UTF-8")
        } else if self.extra_roots.is_empty() {
            // Keep the existing archive and Today cache when no roots were added.
            serde_json::to_string(&paths).expect("source paths encode as integers")
        } else {
            serde_json::to_string(&(paths, &self.extra_roots))
                .expect("configured source paths are UTF-8")
        }
    }
}

#[derive(Eq, PartialEq)]
struct Calendar {
    day: NaiveDate,
    zone: String,
}

impl Calendar {
    fn read() -> Result<Self, &'static str> {
        let zone = iana_time_zone::get_timezone()
            .map_err(|_| "Could not determine the local time zone.")?;
        Ok(Self {
            day: Local::now().date_naive(),
            zone,
        })
    }
}

fn scan_today(
    config: &Config,
    calendar: &Calendar,
    stopping: &AtomicBool,
    live_rate: bool,
) -> Result<(Snapshot, ModelCounters), &'static str> {
    let date = calendar.day.to_string();
    let bytes = run_report(
        config,
        &calendar.zone,
        SESSION_GROUP,
        ["--since", &date, "--until", &date],
        || stopping.load(Ordering::Relaxed),
    )?;
    parse_report(&bytes, calendar.day, live_rate)
}

fn scan_sessions(
    config: &Config,
    calendar: &Calendar,
    titles: &mut TitleCache,
    agents: &agent_sources::AgentRoots,
    cancelled: impl Fn() -> bool,
) -> Result<SessionIndex, &'static str> {
    let bytes = run_report(
        config,
        &calendar.zone,
        SESSION_WORKSPACE_GROUP,
        std::iter::empty::<&str>(),
        &cancelled,
    )?;
    let report: Report = serde_json::from_slice(&bytes)
        .map_err(|_| "The scanner returned unreadable session history.")?;
    let reported_titles: Vec<_> = report
        .sessions
        .iter()
        .filter_map(|time| {
            let title = time.title.as_deref()?.trim();
            (!time.client.is_core() && !title.is_empty()).then(|| {
                (
                    (time.client, time.session_id.clone()),
                    title.chars().take(160).collect(),
                )
            })
        })
        .collect();
    let mut snapshot = read_usage(report, calendar.day, SESSION_WORKSPACE_GROUP, None)?;
    let wsl_files = if config.scan_wsl {
        config.wsl_sources.read(&config.cache, &cancelled).roots
    } else {
        Vec::new()
    };
    let roots = config
        .roots()
        .chain(wsl_files)
        .chain(agents.transcripts.iter().cloned())
        .chain(source_paths::buddy_roots(&config.scanner_home));
    let mut catalog = titles.scan(config, roots, &snapshot.sessions, &cancelled);
    transcripts::append_reasonix_sessions(
        config,
        &mut snapshot.sessions,
        &mut catalog.sources,
        &cancelled,
    );
    for (key, title) in reported_titles {
        if let Some(source) = catalog.sources.get_mut(&key) {
            source.title.get_or_insert(title);
        }
    }
    let mut index = SessionIndex::new(snapshot.sessions, catalog.sources);
    index.more_titles = catalog.more_titles;
    Ok(index)
}

fn read_projects(
    report: Report,
    day: NaiveDate,
    range: ProjectRange,
) -> Result<ProjectReport, &'static str> {
    if report.group_by != SESSION_WORKSPACE_GROUP {
        return Err("The scanner did not return project usage.");
    }
    let mut projects = BTreeMap::new();
    let mut totals = empty_tool_counts::<u128>();
    for row in report.entries {
        let tokens = row.tokens()?;
        totals[row.client.index()] += u128::from(tokens.total());
        let key = row.workspace_key.filter(|key| !key.trim().is_empty());
        let project = projects.entry(key.clone()).or_insert_with(|| {
            let name = match key.as_deref() {
                Some(key) => row
                    .workspace_label
                    .as_deref()
                    .and_then(project_label)
                    .or_else(|| project_label(key))
                    .unwrap_or("Unnamed project"),
                None => "Unassigned",
            };
            let name = name.to_owned();
            Project::new(key, name)
        });
        project.add(
            row.client,
            row.client.local_model(row.model),
            row.session_id.filter(|_| row.client != Tool::Reasonix),
            tokens,
        )?;
    }
    let mut rows: Vec<_> = projects.into_values().collect();
    rows.sort_by_key(|project| std::cmp::Reverse(project.tokens.total()));
    Ok(ProjectReport {
        day,
        range,
        rows,
        totals,
    })
}

fn scan_projects(
    config: &Config,
    calendar: &Calendar,
    range: ProjectRange,
    cancelled: impl Fn() -> bool,
) -> Result<ProjectReport, &'static str> {
    let arguments = range.start(calendar.day).map(|start| {
        [
            "--since".into(),
            start.to_string(),
            "--until".into(),
            calendar.day.to_string(),
        ]
    });
    let bytes = run_report(
        config,
        &calendar.zone,
        SESSION_WORKSPACE_GROUP,
        arguments.into_iter().flatten(),
        cancelled,
    )?;
    let report = serde_json::from_slice(&bytes)
        .map_err(|_| "The scanner returned unreadable project usage.")?;
    read_projects(report, calendar.day, range)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WindowBatch<R> {
    schema_version: u8,
    windows: BTreeMap<String, R>,
}

fn scan_history(
    config: &Config,
    calendar: &Calendar,
    first: NaiveDate,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<Snapshot>, &'static str> {
    scan_history_with_extra(config, calendar, first, None, cancelled).map(|(days, _)| days)
}

fn scan_history_with_extra(
    config: &Config,
    calendar: &Calendar,
    first: NaiveDate,
    extra: Option<NaiveDate>,
    cancelled: impl Fn() -> bool,
) -> Result<(Vec<Snapshot>, Option<Snapshot>), &'static str> {
    let dates: Vec<_> = first
        .iter_days()
        .take_while(|day| *day < calendar.day)
        .collect();
    let arguments = dates
        .iter()
        .enumerate()
        .flat_map(|(i, day)| ["--window".to_owned(), format!("d{i}:{day}:{day}")])
        .chain(
            extra
                .into_iter()
                .flat_map(|day| ["--window".to_owned(), format!("extra:{day}:{day}")]),
        );
    let bytes = run_report(config, &calendar.zone, SESSION_GROUP, arguments, cancelled)?;
    let mut batch: WindowBatch<Report> = serde_json::from_slice(&bytes)
        .map_err(|_| "The scanner returned an unreadable history report.")?;
    if batch.schema_version != 1 {
        return Err("The scanner did not return all history dates.");
    }
    let optional = extra.and_then(|day| {
        let report = batch.windows.remove("extra")?;
        read_usage(report, day, SESSION_GROUP, None).ok()
    });
    if batch.windows.len() != dates.len() {
        return Err("The scanner did not return all history dates.");
    }
    let days = dates
        .into_iter()
        .enumerate()
        .map(|(i, day)| {
            let report = batch
                .windows
                .remove(&format!("d{i}"))
                .ok_or("A history date is missing from the report.")?;
            read_usage(report, day, SESSION_GROUP, None)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok((days, optional))
}

fn run_report(
    config: &Config,
    zone: &str,
    group: &str,
    arguments: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<u8>, &'static str> {
    let common = [
        "--offline",
        "--bucket-timezone",
        zone,
        "--json",
        "--group-by",
        group,
        "--no-spinner",
    ];
    let mut command = Command::new(&config.scanner);
    command.args(common).args(arguments);
    scan_with_sources(config, command, cancelled)
}

fn scan_lifetime(
    config: &Config,
    calendar: &Calendar,
    cancelled: impl Fn() -> bool,
) -> Result<ModelReport, &'static str> {
    let ModelInputs { report, graph } = scan_model_inputs(config, calendar, false, cancelled)?;
    parse_lifetime(&report, graph.as_deref(), calendar.day)
}

fn scan_recent_models(
    config: &Config,
    calendar: &Calendar,
    cancelled: impl Fn() -> bool,
) -> Result<RecentModelReports, &'static str> {
    let ModelInputs { report, graph } = scan_model_inputs(config, calendar, true, cancelled)?;
    parse_recent_models(&report, graph.as_deref(), calendar.day)
}

fn scan_model_trends(
    config: &Config,
    calendar: &Calendar,
    cancelled: impl Fn() -> bool,
) -> Result<ModelTrends, &'static str> {
    let first = history::window_start(calendar.day);
    let mut graph = graph_command(config, calendar);
    graph.args([
        "--since",
        &first.to_string(),
        "--until",
        &calendar.day.to_string(),
    ]);
    let bytes = scan_with_sources(config, graph, cancelled)?;
    let graph: Graph = serde_json::from_slice(&bytes)
        .map_err(|_| "The scanner returned unreadable model trends.")?;
    let mut days = BTreeMap::<_, DailyModels>::new();
    for day in graph.contributions {
        if !(first..=calendar.day).contains(&day.date) {
            continue;
        }
        for row in day.clients {
            let tool = row.client.tool;
            let tokens = row.tokens.counts(tool)?.total();
            if tokens > 0 {
                let sum = days
                    .entry(day.date)
                    .or_default()
                    .entry(tool)
                    .or_default()
                    .entry(shared_model_label(tool.model_label(&row.model_id)).to_owned())
                    .or_default();
                *sum = sum
                    .checked_add(tokens)
                    .ok_or("The model token total is too large.")?;
            }
        }
    }
    Ok(ModelTrends {
        through: calendar.day,
        days,
    })
}

fn graph_command(config: &Config, calendar: &Calendar) -> Command {
    let mut graph = Command::new(&config.scanner);
    graph.args([
        "graph",
        "--offline",
        "--bucket-timezone",
        &calendar.zone,
        "--no-spinner",
    ]);
    graph
}

struct ModelInputs {
    report: Vec<u8>,
    graph: Option<Vec<u8>>,
}

fn scan_model_inputs(
    config: &Config,
    calendar: &Calendar,
    recent: bool,
    cancelled: impl Fn() -> bool,
) -> Result<ModelInputs, &'static str> {
    let common = [
        "--offline",
        "--bucket-timezone",
        &calendar.zone,
        "--no-spinner",
    ];
    let mut model = Command::new(&config.scanner);
    model
        .args(common)
        .args(["--json", "--group-by", "client,model"]);
    let mut graph = graph_command(config, calendar);
    if recent {
        let day = calendar.day;
        let first = month_start(day);
        model
            .arg("--window")
            .arg(format!("today:{day}:{day}"))
            .arg("--window")
            .arg(format!("month:{first}:{day}"));
        graph.args(["--since", &first.to_string(), "--until", &day.to_string()]);
    }
    let report = scan_with_sources(config, model, &cancelled)?;
    if cancelled() {
        return Err("Model scan interrupted.");
    }
    // A missing graph still leaves verifiable token counts for these windows.
    let graph = scan_with_sources(config, graph, &cancelled).ok();
    if cancelled() {
        return Err("Model scan interrupted.");
    }
    Ok(ModelInputs { report, graph })
}

fn scan_with_sources(
    config: &Config,
    mut command: Command,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<u8>, &'static str> {
    let cursor = config.cursor_ready();
    config.amp_mirror.prepare(config)?;
    command.args([
        "--client",
        scanner_clients(cursor, config.antigravity_cache_ready, config.catpaw),
    ]);
    let result = run_scanner(config, command, cancelled)?;
    config.amp_mirror.verify(config)?;
    if cursor && !config.cursor_ready() {
        return Err("Cursor export folders changed while the scanner was reading them.");
    }
    Ok(result)
}

fn run_scanner(
    config: &Config,
    mut command: Command,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<u8>, &'static str> {
    let wsl = if config.scan_wsl {
        config.wsl_sources.read(&config.cache, &cancelled)
    } else {
        wsl::Roots::default()
    };
    if cancelled() {
        return Err("The scanner stopped before returning a report.");
    }
    let extra = config.scan_path_env(wsl.roots.into_iter().chain(wsl.snapshots.roots()));
    let mut child = command
        .env("HOME", &config.scanner_home)
        .env("USERPROFILE", &config.home)
        .env("CODEX_HOME", &config.codex_home)
        .env("CLAUDE_CONFIG_DIR", &config.claude_home)
        .env("TOKSCALE_CONFIG_DIR", &config.cache)
        .env("TOKSCALE_EXTRA_DIRS", extra)
        .env_remove(crate::hub::SECRET_ENV)
        .env("TOKSCALE_HEADLESS_DIR", config.cache.join("headless"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|_| "Could not start Tokscale. Check the scanner path.")?;
    let stdout = child.stdout.take().expect("scanner output is piped");
    let read_report = thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.take(REPORT_LIMIT + 1).read_to_end(&mut bytes)?;
        Ok::<_, std::io::Error>(bytes)
    });
    let start = Instant::now();
    let result = loop {
        if cancelled() || start.elapsed() >= SCAN_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            break Err("The scanner stopped before returning a report.");
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break Ok(()),
            Ok(Some(_)) => break Err("The scanner could not finish this report."),
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err("Could not read the scanner status.");
            }
        }
    };
    let bytes = read_report.join();
    result?;
    let bytes = bytes
        .ok()
        .and_then(Result::ok)
        .ok_or("Could not read the scanner output.")?;
    if bytes.len() as u64 > REPORT_LIMIT {
        return Err("The scanner report is too large for this prototype.");
    }
    Ok(bytes)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DetailView {
    Sessions,
    Projects(ProjectRange),
    Activity,
    ModelTrends,
}

pub enum DetailReport {
    Sessions(SessionIndex),
    Projects(Box<ProjectReport>),
    Activity {
        history: History,
        warning: Option<&'static str>,
    },
    ModelTrends(ModelTrends),
}

fn scan_activity(
    config: &Config,
    calendar: &Calendar,
    store: &mut Store,
    cancelled: impl Fn() -> bool,
) -> Result<DetailReport, &'static str> {
    let first = history::activity_start(calendar.day);
    let warning = scan_history(config, calendar, first, &cancelled)
        .and_then(|days| {
            // Empty days need no new file. Saved session totals survive log removal.
            let mut saved = true;
            for day in days
                .into_iter()
                .filter(|day| !config.preserve_deleted || day.total > 0 || !day.sessions.is_empty())
            {
                if cancelled() {
                    break;
                }
                saved &= store.record(&day).is_ok();
            }
            saved
                .then_some(())
                .ok_or("Some activity days could not be saved.")
        })
        .err();
    if cancelled() {
        return Err("Activity check stopped.");
    }
    Ok(DetailReport::Activity {
        history: store.activity(calendar.day),
        warning,
    })
}

enum Request {
    RefreshPrices,
    PricingChanged,
    TrayQuota(bool),
    HubSessionDays,
    HubTitles,
    Refresh {
        today_only: bool,
    },
    Detail {
        revision: u64,
        view: Option<DetailView>,
    },
    Turns {
        revision: u64,
        transcript: Transcript,
    },
    Titles,
    Changed,
    Stop,
}

pub struct RateReport {
    pub counters: ModelCounters,
    pub observed_at: Instant,
    revision: u64,
}

pub enum Update {
    Lifetime(u64, Result<ModelReport, &'static str>),
    RecentModels(u64, Result<RecentModelReports, &'static str>),
    PriceRefresh(Result<(), &'static str>),
    Reset,
    SourceIdle,
    TrayQuota(Option<Observation>),
    Cached(Snapshot),
    Data(Snapshot, Option<Box<DailyTotal>>, Option<RateReport>),
    History {
        history: History,
        reconciled: bool,
    },
    HistoryError(&'static str),
    HubSessionDays(
        NaiveDate,
        Result<Vec<history::SessionDay>, history::SessionDayError>,
    ),
    HubTitles(u64, Option<crate::transcripts::SharedCodexTitles>),
    Detail {
        revision: u64,
        result: Result<DetailReport, &'static str>,
    },
    Turns {
        revision: u64,
        result: Result<Turns, &'static str>,
    },
    Error(&'static str),
}

pub struct Collector {
    requests: Sender<Request>,
    pub updates: Receiver<Update>,
    stopping: Arc<AtomicBool>,
    refresh_pending: Arc<AtomicBool>,
    detail_revision: Arc<AtomicU64>,
    turn_revision: Arc<AtomicU64>,
    watching_sessions: Arc<AtomicBool>,
    sharing_session_days: Arc<AtomicBool>,
    hub_title_epoch: Arc<AtomicU64>,
    rate_revision: Arc<AtomicU64>,
    price_revision: Arc<AtomicU64>,
    worker: Option<JoinHandle<()>>,
}

impl Collector {
    pub fn start(config: Config, live_rate: bool, wake: impl Fn() + Send + 'static) -> Self {
        Self::start_after(config, live_rate, wake, None)
    }

    pub fn restart(&mut self, config: Config, live_rate: bool, wake: impl Fn() + Send + 'static) {
        self.stop();
        let previous = self.worker.take();
        *self = Self::start_after(config, live_rate, wake, previous);
    }

    fn start_after(
        config: Config,
        live_rate: bool,
        wake: impl Fn() + Send + 'static,
        previous: Option<JoinHandle<()>>,
    ) -> Self {
        let (requests, incoming) = mpsc::channel();
        let (publish, updates) = mpsc::channel();
        let stopping = Arc::new(AtomicBool::new(false));
        let stop_worker = Arc::clone(&stopping);
        let refresh_pending = Arc::new(AtomicBool::new(false));
        let refresh_worker = Arc::clone(&refresh_pending);
        let detail_revision = Arc::new(AtomicU64::new(0));
        let detail_revision_worker = Arc::clone(&detail_revision);
        let turn_revision = Arc::new(AtomicU64::new(0));
        let turn_revision_worker = Arc::clone(&turn_revision);
        let watching_sessions = Arc::new(AtomicBool::new(false));
        let watch_titles = Arc::clone(&watching_sessions);
        let sharing_session_days = Arc::new(AtomicBool::new(false));
        let share_days = Arc::clone(&sharing_session_days);
        let hub_title_epoch = Arc::new(AtomicU64::new(0));
        let share_titles = Arc::clone(&hub_title_epoch);
        let watch_shared_titles = Arc::clone(&hub_title_epoch);
        // Even revisions have live rate disabled.
        let rate_revision = Arc::new(AtomicU64::new(u64::from(live_rate)));
        let rate_requested = Arc::clone(&rate_revision);
        let price_revision = Arc::new(AtomicU64::new(0));
        let price_requested = Arc::clone(&price_revision);
        let forward = requests.clone();
        let worker = {
            thread::spawn(move || {
                if let Some(previous) = previous {
                    // A settings change must finish the old scans before loading the new scope.
                    let _ = previous.join();
                    if stop_worker.load(Ordering::Relaxed) {
                        return;
                    }
                }
                let interval = config.cadence.interval();
                let smart = config.cadence == Cadence::Smart;
                let activity = Arc::new(AtomicBool::new(false));
                let activity_event = Arc::clone(&activity);
                let pending = Arc::new(AtomicBool::new(false));
                let pending_event = Arc::clone(&pending);
                let reset = Arc::new(AtomicBool::new(false));
                let reset_event = Arc::clone(&reset);
                let mut roots: Vec<_> = config
                    .roots()
                    .map(|(_, path)| path)
                    .chain(source_paths::watch_roots(
                        &config.scanner_home,
                        config.catpaw,
                    ))
                    .chain([config.amp_exports.clone()])
                    .chain(
                        config
                            .antigravity_cache_ready
                            .then(|| config.antigravity_cache.clone()),
                    )
                    .chain(
                        config
                            .cursor_error
                            .is_none()
                            .then(|| config.cursor_cache.clone()),
                    )
                    .chain(
                        (config.cursor_error.is_none() && !config.uses_private_cursor_cache())
                            .then(|| config.cache.join("cursor-cache")),
                    )
                    .collect();
                let codex_db_dir = config.codex_home.join("sqlite");
                let codex_sessions = config.codex_home.join("sessions");
                let quota_sources = Arc::new(tray_quota::Sources::default());
                let quota_events = Arc::clone(&quota_sources);
                let quota_root = codex_sessions.clone();
                let title_dir = codex_db_dir.clone();
                let event_roots = roots.clone();
                let fixed_root_count = roots.len();
                let mut agents = agent_sources::AgentRoots::default();
                let dynamic_roots = Arc::new(Mutex::new(Vec::<PathBuf>::new()));
                let dynamic_events = Arc::clone(&dynamic_roots);
                let codex_home = config.codex_home.clone();
                let title_pending = Arc::new(AtomicBool::new(false));
                let title_event = Arc::clone(&title_pending);
                let mut watcher = config
                    .cadence
                    .watches_sources()
                    .then(|| {
                        notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                            let relevant = match event {
                                Ok(event) => {
                                    if matches!(event.kind, EventKind::Access(_))
                                        || (!event.paths.is_empty()
                                            && event.paths.iter().all(|path| {
                                                path.file_name()
                                                    .and_then(|name| name.to_str())
                                                    .is_some_and(|name| name.ends_with(".db-shm"))
                                            }))
                                    {
                                        return;
                                    }
                                    quota_events.note_changes(&quota_root, &event.paths);
                                    if !event.paths.is_empty()
                                        && event
                                            .paths
                                            .iter()
                                            .all(|path| title_file(&codex_home, path))
                                    {
                                        if smart {
                                            activity_event.store(true, Ordering::Relaxed);
                                        }
                                        if ((!smart && watch_titles.load(Ordering::Relaxed))
                                            || watch_shared_titles.load(Ordering::Relaxed) != 0)
                                            && !title_event.swap(true, Ordering::Relaxed)
                                        {
                                            let _ = forward.send(Request::Titles);
                                        }
                                        return;
                                    }
                                    let dynamic =
                                        dynamic_events.lock().expect("Agent watch roots lock");
                                    let roots = event_roots.iter().chain(dynamic.iter());
                                    let topology = matches!(
                                        event.kind,
                                        EventKind::Create(CreateKind::Folder | CreateKind::Any)
                                            | EventKind::Remove(
                                                RemoveKind::Folder | RemoveKind::Any
                                            )
                                            | EventKind::Modify(ModifyKind::Name(_))
                                    ) && event.paths.iter().any(|path| {
                                        roots.clone().any(|root| root.starts_with(path))
                                    });
                                    if topology {
                                        reset_event.store(true, Ordering::Relaxed);
                                    }
                                    event.paths.is_empty()
                                        || event.paths.iter().any(|path| {
                                            path == &title_dir
                                                || roots.clone().any(|root| {
                                                    source_paths::relevant_change(root, path)
                                                })
                                        })
                                }
                                Err(_) => {
                                    reset_event.store(true, Ordering::Relaxed);
                                    true
                                }
                            };
                            if relevant {
                                if smart {
                                    activity_event.store(true, Ordering::Relaxed);
                                } else if !pending_event.swap(true, Ordering::Relaxed) {
                                    let _ = forward.send(Request::Changed);
                                }
                            }
                        })
                        .ok()
                    })
                    .flatten();
                let mut watched = BTreeMap::new();
                let source_key = config.source_key();
                let _amp_cleanup = amp_cache::Cleanup::new(&config);
                let cursor_source = config
                    .cursor_error
                    .is_none()
                    .then(|| config.cursor_cache.to_string_lossy().into_owned());
                let antigravity_source = serde_json::to_string(&(
                    config.scanner_home.to_string_lossy(),
                    config
                        .antigravity_cache_ready
                        .then(|| config.antigravity_cache.to_string_lossy()),
                ))
                .expect("source paths encode as strings");
                let amp_source = serde_json::to_string(&(
                    source_paths::amp_legacy(&config.scanner_home).to_string_lossy(),
                    config.amp_exports.to_string_lossy(),
                ))
                .expect("source paths encode as strings");
                let sources = history::Sources {
                    cursor: cursor_source,
                    antigravity: Some(antigravity_source),
                    amp: Some(amp_source),
                    catpaw: config.catpaw,
                };
                let state_root = config.state_root();
                let mut active: Option<(Calendar, Store)> = None;
                let mut next_today = Instant::now();
                let mut next_history = Some(next_today);
                let mut next_lifetime = Some(next_today);
                let mut next_recent = Some(next_today);
                let mut next_detail = Some(next_today);
                let mut next_shared_titles = None;
                let mut detail = None;
                let mut titles = TitleCache::default();
                let mut turns_request = None;
                let mut active_revision = 0;
                let mut open_detail_scan = false;
                let mut refresh_prices = false;
                let mut first_today = true;
                let mut force_today = true;
                let mut smart_dirty = false;
                let mut event_limit = None;
                let mut show_quota = false;
                let mut read_quota = false;
                let mut last_quota = None;
                let send = |update| {
                    if publish.send(update).is_ok() {
                        wake();
                    }
                };
                while !stop_worker.load(Ordering::Relaxed) {
                    let now = Instant::now();
                    let calendar = match Calendar::read() {
                        Ok(calendar) => calendar,
                        Err(message) => {
                            send(Update::Error(message));
                            // A user-requested stop can wake the retry wait.
                            match incoming.recv_timeout(RETRY) {
                                Ok(Request::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                                Ok(Request::RefreshPrices) => refresh_prices = true,
                                Ok(Request::TrayQuota(enabled)) => {
                                    show_quota = enabled;
                                    read_quota |= quota_sources.set_enabled(enabled);
                                }
                                Ok(Request::PricingChanged) => {
                                    next_lifetime = Some(now);
                                    next_recent = Some(now);
                                }
                                Ok(Request::HubSessionDays) => next_history = Some(now),
                                Ok(Request::HubTitles) => next_shared_titles = Some(now),
                                Ok(Request::Detail { revision, view }) => {
                                    active_revision = revision;
                                    detail = view;
                                    open_detail_scan = view.is_some();
                                    next_detail = Some(now);
                                }
                                Ok(Request::Turns {
                                    revision,
                                    transcript,
                                }) => {
                                    turns_request = Some((revision, transcript));
                                }
                                Ok(Request::Titles) => {
                                    title_pending.store(false, Ordering::Relaxed);
                                    if share_titles.load(Ordering::Relaxed) != 0 {
                                        next_shared_titles = Some(now + DEBOUNCE);
                                    }
                                }
                                _ => {}
                            }
                            pending.store(false, Ordering::Relaxed);
                            refresh_worker.store(false, Ordering::Relaxed);
                            continue;
                        }
                    };
                    if active
                        .as_ref()
                        .is_none_or(|(previous, _)| previous != &calendar)
                    {
                        if active.is_some() {
                            send(Update::Reset);
                        }
                        let mut store = Store::new(&state_root, &source_key, &calendar.zone)
                            .with_sources(sources.clone());
                        if !config.preserve_deleted {
                            store = store.without_archive();
                        }
                        if let Some(key) = scanner_key(&config)
                            && let Some(cached) = store.load_today(calendar.day, &key)
                        {
                            send(Update::Cached(cached));
                        }
                        send(Update::History {
                            history: store.history(calendar.day),
                            reconciled: false,
                        });
                        active = Some((calendar, store));
                        next_today = now;
                        next_history = Some(now);
                        next_lifetime = Some(now);
                        next_recent = next_lifetime;
                        next_detail = Some(now);
                        first_today = true;
                        force_today = true;
                    }
                    let (calendar, store) =
                        active.as_mut().expect("the active calendar is initialized");
                    if std::mem::take(&mut read_quota) || (show_quota && now >= next_today) {
                        let reading = show_quota
                            .then(|| quota_sources.read(&codex_sessions, Utc::now()))
                            .flatten();
                        if reading != last_quota {
                            last_quota = reading;
                            send(Update::TrayQuota(reading));
                        }
                    }
                    if now >= next_today {
                        agents = agent_sources::roots(&config);
                        let stable_watches = watcher.as_mut().is_some_and(|watcher| {
                            let next_roots = agents
                                .watch_paths()
                                .chain(source_paths::kimi_work_root())
                                .chain(source_paths::extra_cli_roots(&config.scanner_home))
                                .collect::<Vec<_>>();
                            let mut previous =
                                dynamic_roots.lock().expect("Agent watch roots lock");
                            let moved = *previous != next_roots;
                            roots.truncate(fixed_root_count);
                            roots.extend(next_roots.iter().cloned());
                            *previous = next_roots;
                            drop(previous);
                            update_watches(
                                watcher,
                                &roots,
                                &codex_db_dir,
                                &mut watched,
                                reset.swap(false, Ordering::Relaxed),
                            ) && !moved
                        });
                        if smart {
                            smart_dirty |= activity.swap(false, Ordering::Relaxed)
                                || !stable_watches
                                || config.scan_wsl;
                        }
                        if smart && !force_today && !smart_dirty {
                            send(Update::SourceIdle);
                            next_today = now + interval;
                            continue;
                        }
                        force_today = false;
                        let key = scanner_key(&config);
                        let revision = rate_requested.load(Ordering::Relaxed);
                        let enabled = revision % 2 == 1;
                        let update = scan_today(&config, calendar, &stop_worker, enabled);
                        if stop_worker.load(Ordering::Relaxed) {
                            break;
                        }
                        if Calendar::read().as_ref().ok() != Some(&*calendar) {
                            continue;
                        }
                        match update {
                            Ok((snapshot, counters)) => {
                                let rate = enabled.then_some(RateReport {
                                    counters,
                                    observed_at: Instant::now(),
                                    revision,
                                });
                                let archived = store.record(&snapshot).ok();
                                let cached = !config.preserve_deleted
                                    || key.is_some_and(|key| {
                                        store.save_today(&snapshot, &key).is_ok()
                                    });
                                send(Update::Data(snapshot, archived.map(Box::new), rate));
                                if first_today {
                                    send(Update::History {
                                        history: store.history(calendar.day),
                                        reconciled: false,
                                    });
                                    first_today = false;
                                }
                                if archived.is_none() || !cached {
                                    send(Update::HistoryError(
                                        "Could not save usage to the local history.",
                                    ));
                                }
                                let finished = Instant::now();
                                next_today = finished + interval;
                                let source_changed = std::mem::take(&mut smart_dirty);
                                if smart {
                                    // Every new Today observation invalidates export readiness.
                                    // A today-only refresh must wake these scans too in Smart mode.
                                    let after_today = finished + HISTORY_QUIET;
                                    next_history.get_or_insert(after_today);
                                    next_lifetime.get_or_insert(after_today);
                                    next_recent.get_or_insert(after_today);
                                    if source_changed {
                                        next_detail.get_or_insert(after_today);
                                    }
                                }
                            }
                            Err(message) => {
                                send(Update::Error(message));
                                next_today = Instant::now() + RETRY;
                                force_today = true;
                            }
                        }
                        event_limit = None;
                        continue;
                    }
                    let interrupted = || {
                        stop_worker.load(Ordering::Relaxed)
                            || pending.load(Ordering::Relaxed)
                            || refresh_worker.load(Ordering::Relaxed)
                    };
                    let detail_changed =
                        || detail_revision_worker.load(Ordering::Relaxed) != active_revision;
                    let background_interrupted = || interrupted() || detail_changed();
                    if next_shared_titles.is_some_and(|due| now >= due) {
                        let epoch = share_titles.load(Ordering::Relaxed);
                        next_shared_titles = None;
                        if epoch != 0 {
                            let names = crate::transcripts::shared_codex_titles(&config, || {
                                interrupted() || share_titles.load(Ordering::Relaxed) != epoch
                            });
                            if share_titles.load(Ordering::Relaxed) == epoch {
                                let delay = if names.is_some() {
                                    interval
                                } else {
                                    HISTORY_RETRY
                                };
                                send(Update::HubTitles(epoch, names));
                                next_shared_titles = Some(Instant::now() + delay);
                            }
                        }
                    }
                    if let Some((revision, transcript)) = turns_request.take() {
                        let cancelled = || {
                            stop_worker.load(Ordering::Relaxed)
                                || turn_revision_worker.load(Ordering::Relaxed) != revision
                        };
                        if !cancelled() {
                            let result = transcripts::read_turns(&transcript, cancelled);
                            if !cancelled() {
                                send(Update::Turns { revision, result });
                            }
                        }
                        continue;
                    }
                    if refresh_prices && event_limit.is_none() && !interrupted() {
                        let mut command = Command::new(&config.scanner);
                        command.args(["pricing", "refresh", "--json", "--no-spinner"]);
                        let result = run_scanner(&config, command, interrupted);
                        send(Update::PriceRefresh(result.map(|_| ()).map_err(
                            |_| "Could not finish refreshing pricing catalogs. Try again.",
                        )));
                        refresh_prices = false;
                        next_lifetime = Some(Instant::now());
                        next_recent = next_lifetime;
                        continue;
                    }
                    if let Some(view) = detail
                        && !detail_changed()
                        && next_detail.is_some_and(|due| now >= due)
                        && (open_detail_scan || (event_limit.is_none() && !interrupted()))
                    {
                        // Opening or refreshing the view gets one bounded attempt
                        // even during source activity. A queued change schedules a
                        // follow-up scan after Today catches up.
                        let explicit = std::mem::take(&mut open_detail_scan);
                        let cancelled = || {
                            stop_worker.load(Ordering::Relaxed)
                                || detail_changed()
                                || (!explicit && interrupted())
                        };
                        let result = match view {
                            DetailView::Sessions => {
                                scan_sessions(&config, calendar, &mut titles, &agents, cancelled)
                                    .map(DetailReport::Sessions)
                            }
                            DetailView::Projects(range) => {
                                scan_projects(&config, calendar, range, cancelled)
                                    .map(Box::new)
                                    .map(DetailReport::Projects)
                            }
                            DetailView::Activity => {
                                scan_activity(&config, calendar, store, cancelled)
                            }
                            DetailView::ModelTrends => {
                                scan_model_trends(&config, calendar, cancelled)
                                    .map(DetailReport::ModelTrends)
                            }
                        };
                        if Calendar::read().as_ref().ok() != Some(&*calendar) {
                            continue;
                        }
                        next_detail = if cancelled() {
                            Some(Instant::now() + HISTORY_QUIET)
                        } else {
                            let delay = match &result {
                                Err(_)
                                | Ok(DetailReport::Activity {
                                    warning: Some(_), ..
                                }) => Some(HISTORY_RETRY),
                                Ok(DetailReport::Sessions(index)) if index.more_titles => {
                                    Some(HISTORY_QUIET)
                                }
                                Ok(_) => (!smart).then_some(interval),
                            };
                            send(Update::Detail {
                                revision: active_revision,
                                result,
                            });
                            delay.map(|delay| Instant::now() + delay)
                        };
                        continue;
                    }
                    let next_models = [next_lifetime, next_recent].into_iter().flatten().min();
                    if !first_today
                        && event_limit.is_none()
                        && next_models.is_some_and(|due| now >= due)
                        && !background_interrupted()
                    {
                        let revision = price_requested.load(Ordering::Relaxed);
                        let cancelled = || {
                            background_interrupted()
                                || price_requested.load(Ordering::Relaxed) != revision
                        };
                        let recent = next_recent == next_models;
                        let (deadline, update, succeeded) = if recent {
                            let result = scan_recent_models(&config, calendar, cancelled);
                            let succeeded = result.is_ok();
                            (
                                &mut next_recent,
                                Update::RecentModels(revision, result),
                                succeeded,
                            )
                        } else {
                            let result = scan_lifetime(&config, calendar, cancelled);
                            let succeeded = result.is_ok();
                            (
                                &mut next_lifetime,
                                Update::Lifetime(revision, result),
                                succeeded,
                            )
                        };
                        if Calendar::read().as_ref().ok() != Some(&*calendar) {
                            continue;
                        }
                        *deadline = if cancelled() {
                            Some(Instant::now() + HISTORY_QUIET)
                        } else {
                            send(update);
                            let delay = if succeeded {
                                (!smart).then_some(interval)
                            } else {
                                Some(HISTORY_RETRY)
                            };
                            delay.map(|delay| Instant::now() + delay)
                        };
                        continue;
                    }
                    if !first_today
                        && event_limit.is_none()
                        && next_history.is_some_and(|due| now >= due)
                        && !background_interrupted()
                    {
                        let first = history::window_start(calendar.day);
                        let collect_sessions = share_days.load(Ordering::Relaxed);
                        let extra = collect_sessions
                            .then(|| calendar.day.checked_sub_days(chrono::Days::new(30)))
                            .flatten()
                            .filter(|extra| *extra < first);
                        let mut history = scan_history_with_extra(
                            &config,
                            calendar,
                            first,
                            extra,
                            background_interrupted,
                        );
                        if history.is_err() && extra.is_some() && !background_interrupted() {
                            history = scan_history_with_extra(
                                &config,
                                calendar,
                                first,
                                None,
                                background_interrupted,
                            );
                        }
                        if stop_worker.load(Ordering::Relaxed) {
                            break;
                        }
                        if Calendar::read().as_ref().ok() != Some(&*calendar) {
                            continue;
                        }
                        if background_interrupted() {
                            next_history = Some(Instant::now() + HISTORY_QUIET);
                        } else {
                            match history {
                                Ok((days, extra)) => {
                                    let mut saved = true;
                                    let mut shared = collect_sessions.then(|| Ok(Vec::new()));
                                    let mut room = history::MAX_SHARED_SESSIONS;
                                    for day in days {
                                        if background_interrupted() {
                                            break;
                                        }
                                        match store.record(&day) {
                                            Ok(totals) => {
                                                if let Some(Ok(rows)) = &mut shared {
                                                    if let Some(day) =
                                                        store.session_day(&day, totals, &mut room)
                                                    {
                                                        rows.push(day);
                                                    } else {
                                                        shared = Some(Err(
                                                            history::SessionDayError::TooLarge,
                                                        ));
                                                    }
                                                }
                                            }
                                            Err(_) => saved = false,
                                        }
                                    }
                                    if stop_worker.load(Ordering::Relaxed) {
                                        break;
                                    }
                                    if background_interrupted() {
                                        next_history = Some(Instant::now() + HISTORY_QUIET);
                                        continue;
                                    }
                                    if let (Some(Ok(rows)), Some(extra)) = (&mut shared, extra)
                                        && let Some(extra) =
                                            store.extra_session_day(&extra, &mut room)
                                    {
                                        rows.push(extra);
                                    }
                                    send(Update::History {
                                        history: store.history(calendar.day),
                                        reconciled: saved,
                                    });
                                    if share_days.load(Ordering::Relaxed) {
                                        let rows = if saved {
                                            shared.unwrap_or(Err(
                                                history::SessionDayError::Unavailable,
                                            ))
                                        } else {
                                            Err(history::SessionDayError::Unavailable)
                                        };
                                        send(Update::HubSessionDays(calendar.day, rows));
                                    }
                                    if !saved {
                                        send(Update::HistoryError(
                                            "Some history days could not be saved.",
                                        ));
                                    }
                                    let delay = if saved {
                                        (!smart).then_some(interval)
                                    } else {
                                        Some(HISTORY_RETRY)
                                    };
                                    next_history = delay.map(|delay| Instant::now() + delay);
                                }
                                Err(message) => {
                                    send(Update::HistoryError(message));
                                    next_history = Some(Instant::now() + HISTORY_RETRY);
                                }
                            }
                        }
                        continue;
                    }
                    let wake_at = if first_today || event_limit.is_some() {
                        next_today
                    } else {
                        [
                            next_history,
                            next_models,
                            next_detail.filter(|_| detail.is_some()),
                            next_shared_titles,
                        ]
                        .into_iter()
                        .flatten()
                        .fold(next_today, Instant::min)
                    };
                    let wait = wake_at
                        .saturating_duration_since(Instant::now())
                        .min(CLOCK_CHECK);
                    match incoming.recv_timeout(wait) {
                        Ok(Request::TrayQuota(enabled)) => {
                            show_quota = enabled;
                            read_quota |= quota_sources.set_enabled(enabled);
                        }
                        Ok(Request::HubSessionDays) => next_history = Some(Instant::now()),
                        Ok(Request::HubTitles) => next_shared_titles = Some(Instant::now()),
                        Ok(Request::RefreshPrices) => {
                            refresh_prices = true;
                        }
                        Ok(Request::PricingChanged) => {
                            next_lifetime = Some(Instant::now());
                            next_recent = next_lifetime;
                        }
                        Ok(Request::Refresh { today_only }) => {
                            refresh_worker.store(false, Ordering::Relaxed);
                            if config.scan_wsl && !today_only {
                                config.wsl_sources.invalidate();
                            }
                            next_today = Instant::now();
                            force_today = true;
                            if !today_only {
                                next_history = Some(next_today);
                                next_lifetime = Some(next_today);
                                next_recent = next_lifetime;
                                next_detail = Some(next_today);
                            }
                        }
                        Ok(Request::Detail { revision, view }) => {
                            active_revision = revision;
                            detail = view;
                            open_detail_scan = view.is_some();
                            next_detail = Some(Instant::now());
                        }
                        Ok(Request::Turns {
                            revision,
                            transcript,
                        }) => {
                            turns_request = Some((revision, transcript));
                        }
                        Ok(Request::Titles) => {
                            title_pending.store(false, Ordering::Relaxed);
                            if share_titles.load(Ordering::Relaxed) != 0 {
                                let due = Instant::now() + DEBOUNCE;
                                next_shared_titles =
                                    Some(next_shared_titles.map_or(due, |next| next.min(due)));
                            }
                            if detail == Some(DetailView::Sessions) {
                                let due = Instant::now() + DEBOUNCE;
                                next_detail = Some(next_detail.map_or(due, |next| next.min(due)));
                            }
                        }
                        Ok(Request::Changed) => {
                            pending.store(false, Ordering::Relaxed);
                            let now = Instant::now();
                            let limit = *event_limit.get_or_insert(now + MAX_DEBOUNCE);
                            next_today = (now + DEBOUNCE).min(limit);
                            let after_today = next_today + HISTORY_QUIET;
                            next_lifetime = Some(after_today);
                            next_recent = next_lifetime;
                            next_detail = next_lifetime;
                            if !config.preserve_deleted
                                || next_history.is_some_and(|due| due <= now)
                            {
                                next_history = Some(after_today);
                            }
                        }
                        Ok(Request::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => (),
                    }
                }
            })
        };
        Self {
            requests,
            updates,
            stopping,
            refresh_pending,
            detail_revision,
            turn_revision,
            watching_sessions,
            sharing_session_days,
            hub_title_epoch,
            rate_revision,
            price_revision,
            worker: Some(worker),
        }
    }

    fn stop(&self) {
        self.stopping.store(true, Ordering::Relaxed);
        let _ = self.requests.send(Request::Stop);
    }

    pub fn refresh_prices(&self) {
        let _ = self.requests.send(Request::RefreshPrices);
    }

    pub fn reprice(&self) {
        self.price_revision.fetch_add(1, Ordering::Relaxed);
        let _ = self.requests.send(Request::PricingChanged);
    }

    pub fn is_current_price(&self, revision: u64) -> bool {
        self.price_revision.load(Ordering::Relaxed) == revision
    }

    pub fn refresh(&self) {
        self.request_refresh(false);
    }

    pub(crate) fn watch_hub_session_days(&self, enabled: bool) {
        if !self.sharing_session_days.swap(enabled, Ordering::Relaxed) && enabled {
            let _ = self.requests.send(Request::HubSessionDays);
        }
    }

    pub(crate) fn watch_hub_title_index(&self, epoch: u64) {
        if self.hub_title_epoch.swap(epoch, Ordering::Relaxed) != epoch {
            let _ = self.requests.send(Request::HubTitles);
        }
    }

    pub fn set_tray_quota(&self, enabled: bool) {
        let _ = self.requests.send(Request::TrayQuota(enabled));
    }

    fn request_refresh(&self, today_only: bool) {
        self.refresh_pending.store(true, Ordering::Relaxed);
        let _ = self.requests.send(Request::Refresh { today_only });
    }

    pub fn set_live_rate(&self, enabled: bool) {
        let revision = self.rate_revision.load(Ordering::Relaxed);
        if (revision % 2 == 1) != enabled {
            self.rate_revision
                .store(revision.wrapping_add(1), Ordering::Relaxed);
            if enabled {
                self.request_refresh(true);
            }
        }
    }

    pub fn is_current_rate(&self, report: &RateReport) -> bool {
        self.rate_revision.load(Ordering::Relaxed) == report.revision
    }

    pub fn watch_detail(&self, view: Option<DetailView>) -> u64 {
        self.watching_sessions
            .store(view == Some(DetailView::Sessions), Ordering::Relaxed);
        let revision = self
            .detail_revision
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1);
        let _ = self.requests.send(Request::Detail { revision, view });
        revision
    }

    pub fn watch_turns(&self, transcript: Option<Transcript>) -> u64 {
        let revision = self
            .turn_revision
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1);
        if let Some(transcript) = transcript {
            let _ = self.requests.send(Request::Turns {
                revision,
                transcript,
            });
        }
        revision
    }
}

fn title_file(home: &std::path::Path, path: &std::path::Path) -> bool {
    if !path
        .parent()
        .is_some_and(|parent| parent == home || parent == home.join("sqlite"))
    {
        return false;
    }
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name == "session_index.jsonl"
                || (name.starts_with("state_")
                    && [".sqlite", ".sqlite-wal", ".sqlite-shm"]
                        .iter()
                        .any(|suffix| name.ends_with(suffix)))
        })
}

fn scanner_key(config: &Config) -> Option<String> {
    let meta = std::fs::metadata(&config.scanner).ok()?;
    let modified = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    let path: Vec<_> = config.scanner.as_os_str().encode_wide().collect();
    let cursor = config.cursor_ready().then(|| {
        config
            .cursor_cache
            .as_os_str()
            .encode_wide()
            .collect::<Vec<_>>()
    });
    serde_json::to_string(&(
        path,
        meta.len(),
        modified.as_nanos(),
        scanner_clients(
            config.cursor_ready(),
            config.antigravity_cache_ready,
            config.catpaw,
        ),
        cursor,
        config.antigravity_cache_ready.then(|| {
            config
                .antigravity_cache
                .as_os_str()
                .encode_wide()
                .collect::<Vec<_>>()
        }),
        config
            .amp_exports
            .as_os_str()
            .encode_wide()
            .collect::<Vec<_>>(),
        source_paths::amp_legacy(&config.scanner_home)
            .as_os_str()
            .encode_wide()
            .collect::<Vec<_>>(),
    ))
    .ok()
}

fn update_watches(
    watcher: &mut notify::RecommendedWatcher,
    roots: &[PathBuf],
    codex_db_dir: &std::path::Path,
    watched: &mut BTreeMap<PathBuf, RecursiveMode>,
    reset: bool,
) -> bool {
    let mut desired = BTreeMap::new();
    let mut reachable_roots = true;
    for root in roots {
        if let Some(parent) = root.ancestors().skip(1).find(|parent| parent.is_dir()) {
            desired
                .entry(parent.to_path_buf())
                .or_insert(RecursiveMode::NonRecursive);
        } else if !root.is_dir() {
            reachable_roots = false;
        }
        if root.is_dir() {
            desired.insert(root.clone(), RecursiveMode::Recursive);
        }
    }
    if codex_db_dir.is_dir() {
        desired
            .entry(codex_db_dir.to_path_buf())
            .or_insert(RecursiveMode::NonRecursive);
    }
    let unchanged = reachable_roots && !reset && !desired.is_empty() && *watched == desired;
    watched.retain(|path, mode| {
        if !reset && desired.get(path) == Some(mode) {
            return true;
        }
        let _ = watcher.unwatch(path);
        false
    });
    for (path, mode) in desired {
        if let std::collections::btree_map::Entry::Vacant(entry) = watched.entry(path)
            && watcher.watch(entry.key(), mode).is_ok()
        {
            entry.insert(mode);
        }
    }
    unchanged
}

impl Drop for Collector {
    fn drop(&mut self) {
        self.stop();
        if let Some(thread) = self.worker.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::{Value, json};

    fn sample_cost(cost: f64, provenance: Value) -> (Value, Value) {
        let tokens = json!({"input": 6,"output":3,"cacheRead":1,"cacheWrite":0,"reasoning":1});
        let mut entry = tokens.clone();
        entry["client"] = json!("codex");
        entry["model"] = json!("sample");
        entry["cost"] = json!(cost);
        let report = json!({"groupBy":"client,model", "entries":[entry]});
        let graph = json!({"contributions":[{"date":"2026-12-11","clients":[{"client":"codex","modelId":"sample",
            "cost":cost,"costProvenance":provenance,"tokens":tokens}]}]});
        (report, graph)
    }

    fn lifetime(report: &Value, graph: &Value) -> Result<ModelReport, &'static str> {
        parse_lifetime(
            &serde_json::to_vec(report).unwrap(),
            Some(&serde_json::to_vec(graph).unwrap()),
            NaiveDate::from_ymd_opt(2026, 12, 11).unwrap(),
        )
    }

    #[test]
    fn kilo_aliases_share_models_without_merging_pricing_evidence() {
        let (mut report, mut graph) = sample_cost(0.25, json!({"kind":"providerReported"}));
        report["entries"][0]["client"] = json!("kilo");
        graph["contributions"][0]["clients"][0]["client"] = json!("kilo");
        let mut addon = report["entries"][0].clone();
        addon["client"] = json!("kilocode");
        addon["cost"] = json!(0.5);
        report["entries"].as_array_mut().unwrap().push(addon);
        let mut addon = graph["contributions"][0]["clients"][0].clone();
        addon["client"] = json!("kilocode");
        addon["cost"] = json!(0.5);
        graph["contributions"][0]["clients"]
            .as_array_mut()
            .unwrap()
            .push(addon);
        let result = lifetime(&report, &graph).unwrap();
        let model = result.models[&Tool::Kilo]["sample"];
        assert_eq!(
            (model.tokens.total(), model.cost_usd, model.unpriced_tokens),
            (20, 0.75, 0)
        );
    }

    #[test]
    fn recent_model_windows_use_local_calendar_dates_and_distinct_coverage() {
        for (day, first, previous, next) in [
            ("2024-02-29", "2024-02-01", "2024-01-31", "2024-03-01"),
            ("2026-01-03", "2026-01-01", "2025-12-31", "2026-01-04"),
        ] {
            let day: NaiveDate = day.parse().unwrap();
            assert_eq!(month_start(day).to_string(), first);
            let (today, mut graph) = sample_cost(0.25, json!({"kind":"estimated"}));
            let mut month = today.clone();
            for field in ["input", "output", "cacheRead", "cacheWrite", "reasoning"] {
                month["entries"][0][field] =
                    json!(2 * today["entries"][0][field].as_u64().unwrap());
            }
            let row = graph["contributions"][0].clone();
            let dates = graph["contributions"].as_array_mut().unwrap();
            dates.clear();
            for date in [previous, first, &day.to_string(), next] {
                let mut row = row.clone();
                row["date"] = json!(date);
                if date == first {
                    row["clients"][0]["costProvenance"]["kind"] = json!("unknown");
                    row["clients"][0]["cost"] = json!(0.0);
                }
                dates.push(row);
            }
            let windows = json!({"schemaVersion":1,"windows":{"today":today,"month":month}});
            let windows = serde_json::to_vec(&windows).unwrap();
            let graph = serde_json::to_vec(&graph).unwrap();
            let reports = parse_recent_models(&windows, Some(&graph), day).unwrap();
            assert!(
                reports
                    .today
                    .matches_totals(day, crate::usage::core_counts(11, 0))
            );
            assert!(
                reports
                    .month
                    .matches_totals(day, crate::usage::core_counts(22, 0))
            );
            assert!(
                !reports
                    .month
                    .matches_totals(day, crate::usage::core_counts(11, 11))
            );
            assert!(
                !reports
                    .today
                    .matches_totals(day.pred_opt().unwrap(), crate::usage::core_counts(11, 0))
            );
            let today = reports.today.models[&Tool::Codex]["sample"];
            let month = reports.month.models[&Tool::Codex]["sample"];
            assert_eq!(today.unpriced_tokens, 0);
            assert_eq!(today.cost_usd, 0.25);
            assert_eq!(month.cost_usd, 0.25);
            assert_eq!(month.unpriced_tokens, 11);
            let offline = parse_recent_models(&windows, None, day).unwrap();
            assert_eq!(
                offline.month.models[&Tool::Codex]["sample"].unpriced_tokens,
                22
            );
        }
        let first: NaiveDate = "2024-03-01".parse().unwrap();
        assert_eq!(month_start(first), first);
    }

    #[test]
    fn lifetime_distinguishes_free_cost_from_missing_or_mixed_provenance() {
        for (provenance, unpriced) in [
            (json!({"kind":"providerReported"}), 0),
            (json!({"kind":"estimated"}), 0),
            (json!({"kind":"unknown"}), 11),
            (json!({"kind":"mixed"}), 11),
            (Value::Null, 11),
        ] {
            let (report, graph) = sample_cost(0.0, provenance);
            let lifetime = lifetime(&report, &graph).unwrap();
            let usage = lifetime.models[&Tool::Codex]["sample"];
            let tool = lifetime.tools[&Tool::Codex];
            assert_eq!(usage.tokens, tool.tokens);
            assert_eq!(usage.cost_usd, tool.cost_usd);
            assert_eq!(usage.unpriced_tokens, tool.unpriced_tokens);
            assert_eq!(usage.tokens.total(), 11);
            assert_eq!(usage.unpriced_tokens, unpriced);
            assert_eq!(usage.cost_usd, 0.0);
        }
        let (report, graph) = sample_cost(0.01, json!({"kind":"mixed"}));
        let usage = lifetime(&report, &graph).unwrap().tools[&Tool::Codex];
        assert_eq!(usage.tokens.total(), 11);
        assert_eq!(usage.unpriced_tokens, 11);
        assert_eq!(usage.cost_usd, 0.0);
    }

    #[test]
    fn lifetime_keeps_known_cost_and_withholds_unmatched_graph_rows() {
        let (mut report, graph) = sample_cost(0.00123456789, json!({"kind":"estimated"}));
        let mut undated = report["entries"][0].clone();
        undated["model"] = json!("undated");
        report["entries"].as_array_mut().unwrap().push(undated);
        let usage = lifetime(&report, &graph).unwrap().tools[&Tool::Codex];
        assert_eq!(usage.tokens.total(), 22);
        assert_eq!(usage.unpriced_tokens, 11);
        assert_eq!(usage.cost_usd, 0.00123456789);

        let missing = parse_lifetime(
            &serde_json::to_vec(&report).unwrap(),
            None,
            NaiveDate::from_ymd_opt(2026, 12, 11).unwrap(),
        )
        .unwrap();
        let usage = missing.tools[&Tool::Codex];
        assert_eq!(usage.tokens.total(), 22);
        assert_eq!(usage.unpriced_tokens, 22);
        assert_eq!(usage.cost_usd, 0.0);
    }

    #[test]
    fn model_rows_reconcile_after_redaction_and_top_model_limit() {
        let (mut report, mut graph) = sample_cost(0.25, json!({"kind":"estimated"}));
        let entry = report["entries"][0].clone();
        let price = graph["contributions"][0]["clients"][0].clone();
        let entries = report["entries"].as_array_mut().unwrap();
        let prices = graph["contributions"][0]["clients"].as_array_mut().unwrap();
        entries.clear();
        prices.clear();
        for n in 0..130 {
            let mut entry = entry.clone();
            let mut price = price.clone();
            let id = format!("model-{n:03}");
            entry["model"] = json!(id);
            price["modelId"] = json!(id);
            if n == 129 {
                entry["input"] = json!(10);
                price["tokens"]["input"] = json!(10);
            }
            entries.push(entry);
            prices.push(price);
        }
        let mut private = entry.clone();
        private["model"] = json!(r"C:\private\run.jsonl");
        entries.push(private);
        let mut claude = entry;
        claude["model"] = json!("model-000");
        claude["client"] = json!("claude");
        entries.push(claude);
        let lifetime = lifetime(&report, &graph).unwrap();
        let rows = &lifetime.models[&Tool::Codex];
        assert_eq!(rows.len(), 129);
        assert!(rows.contains_key("model-129"));
        assert!(!rows.contains_key("model-127"));
        assert!(!rows.contains_key("model-128"));
        assert!(!rows.contains_key(r"C:\private\run.jsonl"));
        let remainder = rows[OTHER_MODELS];
        assert_eq!(remainder.tokens.total(), 33);
        assert_eq!(remainder.cost_usd, 0.5);
        assert_eq!(remainder.unpriced_tokens, 11);
        let mut sum = ModelUsage::default();
        for &row in rows.values() {
            sum.add(row).unwrap();
        }
        let tool = lifetime.tools[&Tool::Codex];
        assert_eq!(sum.tokens, tool.tokens);
        assert_eq!(sum.cost_usd, tool.cost_usd);
        assert_eq!(sum.unpriced_tokens, tool.unpriced_tokens);
        let claude = lifetime.models[&Tool::Claude]["model-000"];
        assert_eq!(claude.tokens.total(), 10);
        assert_eq!(claude.unpriced_tokens, 10);
        assert_eq!(claude.cost_usd, 0.0);
    }

    #[test]
    fn model_labels_allow_provider_ids_and_hide_pathlike_or_oversized_values() {
        for id in [
            "gpt-5.4",
            "claude-sonnet-4-6",
            "anthropic/claude-opus-4-6",
            "cline-pass/glm-5.2",
        ] {
            assert_eq!(shared_model_label(id), id);
        }
        for id in [
            "",
            "private/session",
            "openai/../secret",
            "openai/log.jsonl",
            "C:/Users",
            "gpt\nsecret",
            "<model>",
            "model?token=private",
            &"x".repeat(97),
        ] {
            assert_eq!(shared_model_label(id), OTHER_MODELS);
        }
    }

    #[test]
    fn lifetime_rejects_invalid_fields_and_overflow() {
        for (field, invalid) in [
            ("cost", json!(-1)),
            ("cost", Value::Null),
            ("input", json!(-1)),
            ("output", json!(u64::MAX)),
        ] {
            let (mut report, graph) = sample_cost(0.0, json!({"kind":"estimated"}));
            report["entries"][0][field] = invalid;
            assert!(lifetime(&report, &graph).is_err());
        }
        let (mut report, graph) = sample_cost(1e308, json!({"kind":"estimated"}));
        let row = report["entries"][0].clone();
        report["entries"].as_array_mut().unwrap().push(row);
        assert!(lifetime(&report, &graph).is_err());
    }

    #[test]
    fn combines_model_rows_without_double_counting_reasoning() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 11).unwrap();
        let data = br#"{
          "groupBy":"client,session,model",
          "entries":[
            {"client":"claude","sessionId":"same","model":"a","input":150,"output":60,"cacheRead":0,"cacheWrite":10,"reasoning":7},
            {"client":"codex","sessionId":"same","model":"b","input":90,"output":30,"cacheRead":10,"cacheWrite":0,"reasoning":10,
             "performance":{"timedTokens":70,"timedOutputTokens":25,"timedReasoningTokens":10,"totalDurationMs":2000}},
            {"client":"codex","sessionId":"same","model":"c","input":2,"output":1,"cacheRead":3,"cacheWrite":0,"reasoning":0}
          ],
          "sessions":[{"client":"codex","sessionId":"same","lastActiveMs":42}]
        }"#;
        let (usage, counters) = parse_report(data, day, false).unwrap();
        assert!(counters.is_empty());
        let (enabled, counters) = parse_report(data, day, true).unwrap();
        assert_eq!(enabled.total, usage.total);
        assert_eq!(
            counters.into_values().collect::<Vec<_>>(),
            [Counters {
                timed_tokens: 70,
                timed_output_tokens: 35,
                total_duration_ms: 2000,
            }]
        );
        assert_eq!(usage.total, 366);
        assert_eq!(usage.sessions.len(), 2);
        assert_eq!(usage.sessions[0].tool, Tool::Codex);
        assert_eq!(usage.sessions[0].models.len(), 2);
        assert_eq!(usage.sessions[0].tokens.total(), 146);
    }

    #[test]
    fn joins_workspace_rows_for_each_session_and_skips_unknown_workspace_labels() {
        let day = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        let data = br#"{
          "groupBy":"client,workspace,session,model",
          "entries":[
            {"client":"codex","sessionId":"same","model":"a","workspaceKey":"C:/one","workspaceLabel":"C:/one","input":20,"output":1,"cacheRead":0,"cacheWrite":0},
            {"client":"codex","sessionId":"same","model":"a","workspaceKey":"two","workspaceLabel":"two","input":40,"output":2,"cacheRead":0,"cacheWrite":0},
            {"client":"claude","sessionId":"same","model":"b","workspaceKey":null,"workspaceLabel":"Unknown workspace","input":70,"output":3,"cacheRead":0,"cacheWrite":0}
          ]
        }"#;
        assert!(parse_report(data, day, false).is_err());
        let report = serde_json::from_slice(data).unwrap();
        let usage = read_usage(report, day, SESSION_WORKSPACE_GROUP, None).unwrap();
        assert_eq!(usage.sessions.len(), 2);
        assert_eq!(usage.sessions[0].models["a"].total(), 63);
        assert_eq!(
            usage.sessions[0].projects,
            BTreeSet::from(["one".to_owned(), "two".to_owned()])
        );
        assert_eq!(usage.sessions[1].tokens.total(), 73);
        assert!(usage.sessions[1].projects.is_empty());
        let cached = serde_json::to_string(&usage).unwrap();
        assert!(!cached.contains("projects"));
        assert!(!cached.contains("C:/one"));
    }

    #[test]
    fn projects_keep_workspace_identity_and_count_only_each_workspace_share() {
        let day = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        let data = br#"{
          "groupBy":"client,workspace,session,model",
          "entries":[
            {"client":"codex","sessionId":"same","model":"a","workspaceKey":"C:/one/work","workspaceLabel":"work","input":20,"output":1,"cacheRead":0,"cacheWrite":0},
            {"client":"codex","sessionId":"same","model":"b","workspaceKey":"C:/one/work","workspaceLabel":"work","input":9,"output":0,"cacheRead":0,"cacheWrite":0},
            {"client":"codex","sessionId":"same","model":"a","workspaceKey":"C:/two/work","workspaceLabel":"work","input":40,"output":2,"cacheRead":0,"cacheWrite":0},
            {"client":"claude","sessionId":"same","model":"c","workspaceKey":"C:/one/work","workspaceLabel":"work","input":50,"output":0,"cacheRead":0,"cacheWrite":0},
            {"client":"claude","model":"b","workspaceKey":null,"workspaceLabel":"Unknown workspace","input":70,"output":3,"cacheRead":0,"cacheWrite":0}
          ]
        }"#;
        let report = read_projects(
            serde_json::from_slice(data).unwrap(),
            day,
            ProjectRange::Last7,
        )
        .unwrap();
        assert_eq!(report.rows.len(), 3);
        assert_eq!(report.totals, crate::usage::core_counts(72, 123));
        let first = &report.rows[0];
        assert_eq!(first.key.as_deref(), Some("C:/one/work"));
        assert_eq!(first.tokens.total(), 80);
        assert_eq!(first.models[&Tool::Codex]["a"].total(), 21);
        assert_eq!(first.session_count(), 2);
        assert!(first.matches("one work"));
        let unassigned = &report.rows[1];
        assert_eq!(unassigned.name, "Unassigned");
        assert_eq!(unassigned.tokens.total(), 73);
        assert_eq!(unassigned.session_count(), 0);
        assert_eq!(report.rows[2].name, first.name);
        assert_eq!(report.rows[2].tokens.total(), 42);
        assert_eq!(
            ProjectRange::Month.start(day).unwrap().to_string(),
            "2027-01-01"
        );
        assert_eq!(
            ProjectRange::Last7.start(day).unwrap().to_string(),
            "2026-12-27"
        );
        assert_eq!(ProjectRange::AllTime.start(day), None);
    }
}
