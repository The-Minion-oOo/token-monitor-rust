mod alibaba_team;
mod cli;
mod copilot;
mod kiro;
mod readings;
mod sign_in;
#[cfg(test)]
mod tests;
mod third_party;
mod web;

use chrono::{Local, TimeDelta, Utc};
use eframe::egui::{self, Context, Ui};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, TryRecvError},
};
use std::time::Duration;
use std::{path::Path, process::Command};
use zeroize::{Zeroize, Zeroizing};

use super::http;
use super::hub_receiver::{AccountIdentity, AccountProvider, Receiver as HubReceiver};
use super::limit_checks::{Failure, Job, Origin};
use super::limit_readings::{self, Quota, Status};
use super::{
    BenchmarkEvent, appearance::Palette, emit_benchmark, limit_providers, limit_settings, usage_bar,
};
use readings::{Amount, Reading, Snapshot};

pub(super) fn read_cli_version(path: &Path) -> Option<Vec<u8>> {
    let mut command = Command::new(path);
    command.arg("--version").env_clear();
    if let Some(root) = std::env::var_os("SystemRoot") {
        command.env("SystemRoot", root);
    }
    cli::run_command(command, Duration::from_secs(3), &AtomicBool::new(false)).ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    OpenCode,
    OpenRouterKey,
    OpenRouterCredits,
    Ollama,
    Ark,
    AlibabaToken(BailianSite),
    AlibabaCoding,
    AlibabaTeam,
    Factory,
    DeepSeek,
    MiniMax,
    MiniMaxCn,
    MiniMaxBalance,
    MiniMaxBalanceCn,
    Kimi,
    Cline,
    Copilot,
    KiroReport,
    TypeSafeReport,
    MimoBalance,
    MimoPlanCn,
    ZaiGlobal,
    ZaiChina,
    ZaiTeam,
    Antigravity,
    Muse,
    ThirdParty(third_party::Mode),
    Web(web::Provider),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BailianSite {
    Profile,
    China,
    International,
}

struct Provider {
    id: &'static str,
    label: &'static str,
    source: Source,
}

impl Provider {
    const fn new(id: &'static str, label: &'static str, source: Source) -> Self {
        Self { id, label, source }
    }

    fn find(id: &str) -> Option<&'static Self> {
        PROVIDERS.iter().find(|provider| provider.id == id)
    }
}

/// The id and label of a check.
pub(super) fn provider(id: &str) -> Option<(&'static str, &'static str)> {
    Provider::find(id).map(|provider| (provider.id, provider.label))
}

#[cfg(test)]
pub(super) fn ids() -> Vec<&'static str> {
    PROVIDERS.iter().map(|provider| provider.id).collect()
}

#[cfg(test)]
pub(super) fn reads_a_cli(id: &str) -> bool {
    Provider::find(id).is_some_and(|provider| provider.source.local_command().is_some())
}

/// Whether the CLI of a tool with local usage is on this computer. Volcengine and
/// Alibaba Cloud have no local usage to find, so a new profile leaves them off.
pub(super) fn installed(id: &str) -> bool {
    match id {
        "antigravity" => cli::executable("agy").is_some(),
        "muse" => cli::executable("muse").is_some(),
        _ => false,
    }
}

/// Whether this check can use a sign-in or an API key that is already on this computer.
pub(super) fn reads_a_sign_in(id: &str) -> bool {
    Provider::find(id).is_some_and(|provider| sign_in::reads(provider.source))
}

/// Where the credential is sent, once it has every field its check needs. A server the
/// user chose has no fixed name here, because its address is part of the credential.
pub(super) fn destination(id: &str, credential: &Credential) -> Option<&'static str> {
    let source = Provider::find(id)?.source;
    if !credential.fits(source) {
        return None;
    }
    Some(match source {
        Source::Copilot => "github.com",
        Source::ThirdParty(_) => "",
        Source::Web(web) => web.host(&credential.workspace)?,
        _ => source.endpoint()?.0,
    })
}

/// What to do about a check that needs a credential, in the desktop app's words.
#[allow(dead_code)] // For the single Limits page.
pub(super) fn credential_action(id: &str, status: Status) -> Option<&'static str> {
    let source = Provider::find(id)?.source;
    let key = source.endpoint().is_some() || source == Source::Copilot;
    match status {
        // The two reports are pasted each time, and a CLI has its own sign-in.
        _ if matches!(source, Source::KiroReport | Source::TypeSafeReport) => None,
        _ if source.local_command().is_some() => None,
        Status::Rejected if key => Some("Update API key"),
        Status::Rejected => Some("Update credential"),
        Status::NotSetUp if key => Some("Add API key"),
        Status::NotSetUp => Some("Add credential"),
        _ => None,
    }
}

/// One background check. A saved credential is decrypted here, on the check's own thread.
pub(super) fn check_in_background(job: &Job) -> Result<Quota, Failure> {
    let provider = Provider::find(job.wanted.check).ok_or(Status::NotSetUp)?;
    let source = provider.source;
    let read = |credential: &Credential| source.check(credential, &job.cancelled);
    let snapshot = match &job.wanted.origin {
        Origin::Cli if source.local_command().is_none() => return Err(Status::NotSetUp.into()),
        Origin::Cli => read(&Credential::default())?,
        Origin::Saved(record) => {
            let credential = record.open().ok_or(Status::Rejected)?;
            read(&credential).map_err(|error| saved_failure(source, error))?
        }
        Origin::SignIn => check_sign_in(&sign_in::read(source)?, job.refused, read)?,
    };
    Ok(snapshot.quota(provider.id, job.max_age))
}

fn saved_failure(source: Source, error: Error) -> Failure {
    match (error, source) {
        (Error::Unauthorized, _) => Status::Rejected.into(),
        // OpenCode answers this way without a Go plan or access to a workspace.
        (Error::Forbidden, Source::OpenCode) => error.into(),
        (Error::Forbidden, Source::Web(web::Provider::OpenCodeConsole)) => {
            Status::Unavailable.into()
        }
        (Error::Forbidden, _) => Status::Rejected.into(),
        _ => error.into(),
    }
}

/// Sends a sign-in found on this computer, unless it is the one the provider refused last.
fn check_sign_in(
    credential: &Credential,
    refused: Option<[u8; 32]>,
    read: impl FnOnce(&Credential) -> Result<Snapshot, Error>,
) -> Result<Snapshot, Failure> {
    let sign_in = credential.fingerprint();
    if refused == Some(sign_in) {
        return Err(Failure::refused(sign_in));
    }
    read(credential).map_err(|error| match error {
        Error::Unauthorized => Failure::refused(sign_in),
        error => error.into(),
    })
}

const PROVIDERS: &[Provider] = &[
    Provider::new(
        "alibaba-token",
        "Alibaba Token Plan",
        Source::AlibabaToken(BailianSite::Profile),
    ),
    Provider::new(
        "alibaba-token-cn",
        "Alibaba Token Plan (China)",
        Source::AlibabaToken(BailianSite::China),
    ),
    Provider::new(
        "alibaba-token-international",
        "Alibaba Token Plan (International)",
        Source::AlibabaToken(BailianSite::International),
    ),
    Provider::new(
        "alibaba-coding",
        "Alibaba Coding Plan",
        Source::AlibabaCoding,
    ),
    Provider::new(
        "alibaba-team",
        "Alibaba Team Token Plan",
        Source::AlibabaTeam,
    ),
    Provider::new("antigravity", "Antigravity", Source::Antigravity),
    Provider::new("cline", "ClinePass", Source::Cline),
    Provider::new(
        "commandcode",
        "Command Code dashboard",
        Source::Web(web::Provider::CommandCode),
    ),
    Provider::new("cursor", "Cursor", Source::Web(web::Provider::Cursor)),
    Provider::new("deepseek", "DeepSeek", Source::DeepSeek),
    Provider::new(
        "devin",
        "Devin organization",
        Source::Web(web::Provider::Devin),
    ),
    Provider::new("factory", "Factory Droid", Source::Factory),
    Provider::new("copilot", "GitHub Copilot", Source::Copilot),
    Provider::new(
        "grok",
        "Grok Build credits",
        Source::Web(web::Provider::Grok),
    ),
    Provider::new("kimi", "Kimi Code", Source::Kimi),
    Provider::new("kiro", "Kiro usage report", Source::KiroReport),
    Provider::new("mimo", "MiMo API balance", Source::MimoBalance),
    Provider::new("mimo-plan-cn", "MiMo Token Plan (CN)", Source::MimoPlanCn),
    Provider::new(
        "mimo-console",
        "MiMo console",
        Source::Web(web::Provider::MimoConsole),
    ),
    Provider::new("minimax", "MiniMax Token Plan", Source::MiniMax),
    Provider::new(
        "minimax-cn",
        "MiniMax Token Plan (China)",
        Source::MiniMaxCn,
    ),
    Provider::new(
        "minimax-balance",
        "MiniMax API balance",
        Source::MiniMaxBalance,
    ),
    Provider::new(
        "minimax-balance-cn",
        "MiniMax API balance (China)",
        Source::MiniMaxBalanceCn,
    ),
    Provider::new(
        "mistral",
        "Mistral Vibe console",
        Source::Web(web::Provider::MistralVibe),
    ),
    Provider::new("muse", "Muse Code", Source::Muse),
    Provider::new(
        "newapi-account",
        "New API account",
        Source::ThirdParty(third_party::Mode::NewApiAccount),
    ),
    Provider::new(
        "newapi-key",
        "New API model key",
        Source::ThirdParty(third_party::Mode::NewApiKey),
    ),
    Provider::new("ollama", "Ollama Cloud", Source::Ollama),
    Provider::new("opencode", "OpenCode Go", Source::OpenCode),
    Provider::new(
        "opencode-console",
        "OpenCode console",
        Source::Web(web::Provider::OpenCodeConsole),
    ),
    Provider::new("openrouter", "OpenRouter key usage", Source::OpenRouterKey),
    Provider::new(
        "openrouter-credits",
        "OpenRouter account credits",
        Source::OpenRouterCredits,
    ),
    Provider::new("qoder", "Qoder credits", Source::Web(web::Provider::Qoder)),
    Provider::new(
        "sub2api",
        "Sub2API account",
        Source::ThirdParty(third_party::Mode::Sub2Api),
    ),
    Provider::new(
        "custom-balance",
        "Custom balance API",
        Source::ThirdParty(third_party::Mode::Custom),
    ),
    Provider::new("volcengine", "Volcengine Ark", Source::Ark),
    Provider::new(
        "workbuddy",
        "WorkBuddy (CN)",
        Source::Web(web::Provider::WorkBuddyCn),
    ),
    Provider::new(
        "workbuddy-international",
        "WorkBuddy (International)",
        Source::Web(web::Provider::WorkBuddyInternational),
    ),
    Provider::new("zai", "Z.ai / GLM Global", Source::ZaiGlobal),
    Provider::new("zai-cn", "Z.ai / GLM China", Source::ZaiChina),
    Provider::new("zaiteam", "Z.ai / GLM Team", Source::ZaiTeam),
    Provider::new("zed", "Zed dashboard", Source::Web(web::Provider::Zed)),
    Provider::new("hark", "Hark web session", Source::Web(web::Provider::Hark)),
    Provider::new(
        "manus",
        "Manus web session",
        Source::Web(web::Provider::Manus),
    ),
    Provider::new(
        "notion",
        "Notion AI web session",
        Source::Web(web::Provider::Notion),
    ),
    Provider::new(
        "ollama-web",
        "Ollama web session",
        Source::Web(web::Provider::Ollama),
    ),
    Provider::new(
        "opendesign",
        "OpenDesign web session",
        Source::Web(web::Provider::OpenDesign),
    ),
    Provider::new(
        "stepfun",
        "StepFun web session",
        Source::Web(web::Provider::StepFun),
    ),
    Provider::new(
        "trae",
        "Trae CN IDE session",
        Source::Web(web::Provider::Trae),
    ),
    Provider::new(
        "trae-web",
        "Trae CN dashboard",
        Source::Web(web::Provider::TraeBrowser),
    ),
    Provider::new(
        "typesafe",
        "TypeSafe billing report",
        Source::TypeSafeReport,
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Error {
    Unavailable,
    Invalid,
    MissingCli,
    OldCli,
    CopilotCliVersion,
    KiroReport,
    TypeSafeReport,
    CliFailed,
    CliSignedOut,
    Timeout,
    Unauthorized,
    Forbidden,
    Throttled,
    ThrottledFor(Duration),
    NotFound,
    /// The address moved. Nothing is sent to the new one.
    Redirected,
    NoSignIn,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self {
            wait: match error {
                Error::ThrottledFor(wait) => Some(wait),
                _ => None,
            },
            ..error.status().into()
        }
    }
}

impl Error {
    fn status(self) -> Status {
        match self {
            Self::Unauthorized | Self::CliSignedOut => Status::SignedOut,
            Self::MissingCli
            | Self::OldCli
            | Self::CopilotCliVersion
            | Self::Forbidden
            | Self::NoSignIn => Status::NotSetUp,
            Self::Throttled | Self::ThrottledFor(_) => Status::RateLimited,
            _ => Status::Unavailable,
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::Unavailable | Self::NotFound | Self::Redirected => {
                "No quota or balance was available."
            }
            Self::Invalid => "The provider returned an invalid quota response.",
            Self::MissingCli => "The supported Windows CLI was not found on your PATH.",
            Self::OldCli => "Update the CLI to a version with a supported usage command.",
            Self::CopilotCliVersion => "This quota check uses GitHub Copilot CLI 1.0.125.",
            Self::KiroReport => {
                "Paste the Kiro plan header and its credits line from one usage report."
            }
            Self::TypeSafeReport => "Paste one TypeSafe billing response with a balance and spend.",
            Self::CliFailed => "The usage command failed. Check that you are signed in to the CLI.",
            Self::CliSignedOut => "Sign in to Ark CLI or select an authenticated profile first.",
            Self::Timeout => "The usage command timed out.",
            Self::NoSignIn => "No sign-in was found on this computer.",
            Self::Unauthorized => "The provider rejected the credential.",
            Self::Forbidden => "This credential cannot read the requested account or plan.",
            Self::Throttled | Self::ThrottledFor(_) => {
                "The provider is limiting requests. Try again later."
            }
        }
    }
}

impl From<http::Error> for Error {
    fn from(error: http::Error) -> Self {
        match error {
            http::Error::Status(401) => Self::Unauthorized,
            http::Error::Status(403) => Self::Forbidden,
            http::Error::Status(404) => Self::NotFound,
            http::Error::Status(429) => Self::Throttled,
            http::Error::Status(300..=399) => Self::Redirected,
            http::Error::Wait(wait) => Self::ThrottledFor(wait),
            _ => Self::Unavailable,
        }
    }
}

impl Source {
    fn endpoint(self) -> Option<(&'static str, &'static str, &'static str)> {
        Some(match self {
            Self::OpenCode => (
                "opencode.ai",
                "/inference/go/v1/usage",
                "OpenCode Go API key",
            ),
            Self::Factory => (
                FACTORY_HOST,
                "/api/billing/limits",
                "Factory account API key",
            ),
            Self::DeepSeek => ("api.deepseek.com", "/user/balance", "DeepSeek API key"),
            Self::MiniMax => (
                "www.minimax.io",
                "/v1/token_plan/remains",
                "MiniMax Token Plan API key",
            ),
            Self::MiniMaxCn => (
                "api.minimaxi.com",
                "/v1/token_plan/remains",
                "MiniMax China Token Plan API key",
            ),
            Self::MiniMaxBalance => (
                "api.minimax.io",
                "/account/query_balance",
                "MiniMax API key",
            ),
            Self::MiniMaxBalanceCn => (
                "api.minimaxi.com",
                "/account/query_balance",
                "MiniMax China API key",
            ),
            Self::Kimi => ("api.kimi.com", "/coding/v1/usages", "Kimi Code API key"),
            Self::Cline => (
                "api.cline.bot",
                "/api/v1/users/me/plan/usage-limits",
                "ClinePass API key",
            ),
            Self::MimoBalance => (
                "api.xiaomimimo.com",
                "/v1/platform/balance",
                "MiMo regular API key (sk-)",
            ),
            Self::MimoPlanCn => (
                "token-plan-cn.xiaomimimo.com",
                "/v1/platform/token_plan",
                "MiMo CN Token Plan key (tp-)",
            ),
            Self::ZaiGlobal => (
                "api.z.ai",
                "/api/monitor/usage/quota/limit",
                "GLM Global API key",
            ),
            Self::ZaiChina => (
                "open.bigmodel.cn",
                "/api/monitor/usage/quota/limit",
                "GLM China API key",
            ),
            Self::ZaiTeam => (
                "open.bigmodel.cn",
                "/api/monitor/usage/quota/limit?type=2",
                "GLM Team API key",
            ),
            Self::OpenRouterKey => ("openrouter.ai", "/api/v1/key", "OpenRouter API key"),
            Self::OpenRouterCredits => (
                "openrouter.ai",
                "/api/v1/credits",
                "OpenRouter Management key",
            ),
            Self::Ollama => ("ollama.com", "/api/balance", "Ollama Cloud API key"),
            _ => return None,
        })
    }

    fn accepts_key(self, key: &str) -> bool {
        if self == Self::Copilot {
            return copilot::valid_token(key);
        }
        let prefix = match self {
            Self::MimoBalance => Some("sk-"),
            Self::MimoPlanCn => Some("tp-"),
            _ => None,
        };
        // Cline's own sign-in is sent with its prefix.
        let key = match self {
            Self::Cline => key.strip_prefix("workos:").unwrap_or(key),
            _ => key,
        };
        valid_key(key)
            && prefix.is_none_or(|prefix| {
                key.strip_prefix(prefix)
                    .is_some_and(|suffix| !suffix.is_empty())
            })
    }

    fn local_command(self) -> Option<&'static str> {
        match self {
            Self::Antigravity => Some("agy usage --json"),
            Self::Muse => Some("muse usage --json"),
            Self::Ark => Some("arkcli usage plan --format json"),
            Self::AlibabaToken(_) => Some("bl usage token-plan --output json"),
            Self::AlibabaCoding => Some("bl usage coding-plan --output json"),
            Self::AlibabaTeam => Some("bl token-plan list-seats --output json"),
            _ => None,
        }
    }

    fn check(self, credential: &Credential, cancel: &AtomicBool) -> Result<Snapshot, Error> {
        let key = credential.key.as_str();
        match self {
            Self::Web(web) => web.check(key, &credential.workspace, cancel),
            Self::ThirdParty(mode) => {
                let request = credential.third_party.request(mode);
                request.ok_or(Error::Invalid)?.check(key, cancel)
            }
            Self::Copilot => copilot::check(key, cancel),
            _ => check(self, key, &credential.team, cancel),
        }
    }
}

/// What one check sends: a pasted credential with the fields beside it. It has no `Debug`,
/// and its text is cleared when it goes away.
#[derive(Clone, Default, Deserialize, PartialEq, Serialize)]
pub(super) struct Credential {
    // A field that a saved credential doesn't have yet must not make it unreadable.
    #[serde(default)]
    key: String,
    #[serde(default)]
    workspace: String,
    #[serde(default)]
    team: Team,
    #[serde(default)]
    third_party: third_party::Draft,
}

impl Credential {
    pub(super) fn new(key: String, workspace: String) -> Self {
        let mut credential = Self::default();
        credential.key = key;
        credential.workspace = workspace;
        credential
    }

    fn fits(&self, source: Source) -> bool {
        match source {
            Source::Web(web) => web.configured(&self.key, &self.workspace),
            Source::ThirdParty(mode) => {
                valid_key(&self.key) && self.third_party.request(mode).is_some()
            }
            Source::ZaiTeam => source.accepts_key(&self.key) && self.team.valid(),
            Source::Copilot => source.accepts_key(&self.key),
            _ => source.endpoint().is_some() && source.accepts_key(&self.key),
        }
    }

    /// Tells one sign-in from the next without keeping it.
    fn fingerprint(&self) -> [u8; 32] {
        let mut hash = Sha256::new();
        for part in [&self.key, &self.workspace] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part);
        }
        hash.finalize().into()
    }
}

impl Drop for Credential {
    fn drop(&mut self) {
        let Team {
            organization,
            project,
        } = &mut self.team;
        for text in [&mut self.key, &mut self.workspace, organization, project] {
            text.zeroize();
        }
        self.third_party.clear();
    }
}

const FRESH_FOR: Duration = Duration::from_secs(300);
const FACTORY_HOST: &str = "api.factory.ai";
const FACTORY_IDENTITY: &str = "/api/app/auth/me";
const MAX_KEY_LENGTH: usize = 8192;

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= MAX_KEY_LENGTH
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._~+/=".contains(&byte))
}

#[derive(Default)]
pub(super) struct Limits {
    selected: usize,
    input: Credential,
    task: Option<Task>,
    result: Option<Result<Snapshot, Error>>,
    reported_accounts: Option<Vec<String>>,
    /// The latest reading of each provider for the desktop surfaces. It outlives the page.
    recent: Vec<Quota>,
}

struct Task {
    result: Receiver<Result<Snapshot, Error>>,
    cancelled: Arc<AtomicBool>,
    local: bool,
}

#[derive(Clone, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
struct Team {
    organization: String,
    project: String,
}

impl Team {
    fn valid(&self) -> bool {
        [&self.organization, &self.project].into_iter().all(|id| {
            !id.is_empty()
                && id.len() <= 128
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        })
    }

    fn ui(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        for (title, value) in [
            ("Organization ID", &mut self.organization),
            ("Project ID", &mut self.project),
        ] {
            let label = ui.label(title);
            changed |= ui
                .add(egui::TextEdit::singleline(value).char_limit(128))
                .labelled_by(label.id)
                .changed();
        }
        changed
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

impl Limits {
    pub fn close(&mut self) {
        self.input.key.zeroize();
        self.discard_check();
    }

    fn discard_check(&mut self) {
        self.result = None;
        self.reported_accounts = None;
        // WinHTTP can finish an in-flight read after cancellation. Keep its
        // receiver until it finishes so repeated navigation cannot stack jobs.
        if let Some(task) = &self.task {
            task.cancelled.store(true, Ordering::Relaxed);
        }
    }

    fn begin(&mut self, ctx: Context) {
        let source = PROVIDERS[self.selected].source;
        let credential = self.input.clone();
        self.input.key.zeroize();
        let (sender, result) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        self.task = Some(Task {
            result,
            cancelled: Arc::clone(&cancelled),
            local: source.local_command().is_some() || source == Source::Copilot,
        });
        self.result = None;
        std::thread::spawn(move || {
            let _ = sender.send(source.check(&credential, &cancelled));
            ctx.request_repaint_of(eframe::egui::ViewportId::ROOT);
        });
    }

    fn collect(&mut self) {
        let Some(task) = &self.task else {
            return;
        };
        let result = match task.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(Error::Unavailable),
        };
        if !task.cancelled.load(Ordering::Relaxed) {
            self.finish(result);
        }
        self.task = None;
    }

    fn finish(&mut self, result: Result<Snapshot, Error>) {
        let id = PROVIDERS[self.selected].id;
        if let Some(provider) = limit_readings::Provider::find(id) {
            match &result {
                Ok(snapshot) => {
                    let quota = snapshot.quota(id, TimeDelta::from_std(FRESH_FOR).unwrap());
                    self.recent.retain(|quota| quota.provider != provider);
                    self.recent.extend(quota.current(Utc::now()));
                }
                Err(error) if error.status() == Status::SignedOut => {
                    self.recent.retain(|quota| quota.provider != provider);
                }
                Err(_) => (),
            }
        }
        self.result = Some(result);
    }

    pub(super) fn recent(&self) -> &[Quota] {
        &self.recent
    }

    pub fn finishing_on_quit(&mut self, ctx: &Context) -> bool {
        self.collect();
        let finishing = self.task.as_ref().is_some_and(|task| task.local);
        if finishing {
            ctx.request_repaint_after(Duration::from_millis(25));
        }
        finishing
    }

    pub(super) fn benchmark_accounts(&mut self, fixture: &str) {
        self.close();
        let (source, result) = if let Ok(team) =
            serde_json::from_str::<TeamAccountsFixture>(fixture)
        {
            (Source::ZaiTeam, team.read())
        } else if let Ok(qoder) = serde_json::from_str::<QoderAccountsFixture>(fixture) {
            (Source::Web(web::Provider::Qoder), qoder.read())
        } else if let Ok(command_code) = serde_json::from_str::<CommandCodeAccountsFixture>(fixture)
        {
            (Source::Web(web::Provider::CommandCode), command_code.read())
        } else if let Ok(factory) = serde_json::from_str::<FactoryAccountsFixture>(fixture) {
            (Source::Factory, factory.read())
        } else if let Ok(workbuddy) = serde_json::from_str::<WorkBuddyAccountsFixture>(fixture) {
            (Source::Web(web::Provider::WorkBuddyCn), workbuddy.read())
        } else if let Ok(sub2api) =
            serde_json::from_str::<third_party::Sub2ApiAccountsFixture>(fixture)
        {
            (
                Source::ThirdParty(third_party::Mode::Sub2Api),
                sub2api.read(),
            )
        } else {
            (
                Source::Ark,
                readings::parse(Source::Ark, fixture.as_bytes(), Utc::now()),
            )
        };
        if let Some(index) = PROVIDERS
            .iter()
            .position(|provider| provider.source == source)
        {
            self.selected = index;
            self.result = Some(result);
        }
    }

    pub(super) fn benchmark_identity(&self, row: usize) -> Option<&AccountIdentity> {
        let result = self.result.as_ref()?.as_ref().ok()?;
        if Utc::now() >= result.observed + FRESH_FOR {
            return None;
        }
        result.rows.get(row)?.account.as_ref()
    }

    pub fn ui(
        &mut self,
        ui: &mut Ui,
        checks_enabled: bool,
        hub: &mut HubReceiver,
        benchmark: bool,
    ) {
        let checking = self.task.is_some();
        self.collect();
        if checking && self.task.is_none() {
            // The other surfaces read it on the next pass.
            ui.ctx().request_repaint();
        }
        egui::ScrollArea::vertical()
            .id_salt("tool-quota-page")
            .show(ui, |ui| self.form(ui, checks_enabled, hub, benchmark));
    }

    fn form(&mut self, ui: &mut Ui, checks_enabled: bool, hub: &mut HubReceiver, benchmark: bool) {
        let before = self.selected;
        ui.heading("Tool quotas");
        let color = limit_providers::find(PROVIDERS[self.selected].id)
            .map_or("default", |entry| entry.color);
        let color = Palette::workspace(ui).vendor(color);
        ui.horizontal(|ui| {
            let size = egui::vec2(10.0, ui.spacing().interact_size.y);
            let (mark, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            ui.painter().circle_filled(mark.center(), 4.0, color);
            egui::ComboBox::from_id_salt("tool-quota-provider")
                .selected_text(PROVIDERS[self.selected].label)
                .show_ui(ui, |ui| {
                    for (index, provider) in PROVIDERS.iter().enumerate() {
                        ui.push_id(provider.id, |ui| {
                            ui.selectable_value(&mut self.selected, index, provider.label);
                        });
                    }
                });
        });
        if before != self.selected {
            self.close();
            self.input = Credential::default();
        }
        let provider = &PROVIDERS[self.selected];
        let report_labels = match provider.source {
            Source::KiroReport => Some((
                "Paste the plan and credits from Kiro’s interactive /usage report. Windows reads the text locally.",
                "Kiro usage report",
                "Import usage report",
            )),
            Source::TypeSafeReport => Some((
                "Paste the billing JSON from your selected TypeSafe organization. Windows reads the report locally.",
                "TypeSafe billing JSON",
                "Import billing report",
            )),
            _ => None,
        };
        let import_report = report_labels.is_some();
        let key_label = if let Some((host, _, label)) = provider.source.endpoint() {
            ui.label(format!("Read from {host}. The key is used for one check."));
            if provider.source == Source::ZaiTeam && self.input.team.ui(ui) {
                self.close();
            }
            Some(label)
        } else if provider.source == Source::Copilot {
            ui.label("Use GitHub Copilot CLI 1.0.125 and a GitHub user token for one quota check.");
            Some("GitHub Copilot user token")
        } else if let Some((instructions, label, _)) = report_labels {
            ui.label(instructions);
            Some(label)
        } else if let Source::ThirdParty(mode) = provider.source {
            if self.input.third_party.ui(ui, mode) {
                self.close();
            }
            if let Some(request) = self.input.third_party.request(mode) {
                ui.label(format!(
                    "Read from {}. The key is used for one check.",
                    request.origin()
                ));
            }
            Some(mode.key_label())
        } else if let Source::Web(web) = provider.source {
            if let Some(host) = web.host(&self.input.workspace) {
                ui.label(format!(
                    "Read from {host}. The session is used for one check."
                ));
            } else if web == web::Provider::Qoder {
                ui.label("Use the URL and Cookie from the same Qoder usage request.");
            }
            if let Some((scope_label, limit)) = web.scope_field() {
                let label = ui.label(scope_label);
                if ui
                    .add(egui::TextEdit::singleline(&mut self.input.workspace).char_limit(limit))
                    .labelled_by(label.id)
                    .changed()
                {
                    self.close();
                }
            }
            Some(web.input_label())
        } else {
            None
        };
        let input_valid = if let Some(label) = key_label {
            let edit = if import_report {
                egui::TextEdit::multiline(&mut self.input.key).desired_rows(4)
            } else {
                egui::TextEdit::singleline(&mut self.input.key).password(true)
            };
            let mut field = edit
                .id_salt(("tool-quota-key", provider.id))
                .char_limit(MAX_KEY_LENGTH + 1)
                .hint_text(label)
                .show(ui);
            field.state.clear_undoer();
            field.state.store(ui.ctx(), field.response.id);
            if field.response.changed() {
                self.discard_check();
            }
            if self.input.key.len() > MAX_KEY_LENGTH {
                ui.label(if import_report {
                    "The usage report exceeds 8 KiB."
                } else {
                    "The credential exceeds 8 KiB."
                });
                false
            } else if import_report {
                !self.input.key.trim().is_empty()
            } else {
                self.input.fits(provider.source)
            }
        } else if let Some(command) = provider.source.local_command() {
            ui.label(format!("Read from your signed-in CLI using {command}."));
            true
        } else {
            return;
        };
        if ui
            .add_enabled(
                input_valid && self.task.is_none() && checks_enabled,
                egui::Button::new(report_labels.map_or("Check quota", |(_, _, action)| action)),
            )
            .clicked()
        {
            if import_report {
                let report = Zeroizing::new(std::mem::take(&mut self.input.key));
                let observed = Utc::now();
                self.finish(if provider.source == Source::TypeSafeReport {
                    readings::typesafe_report(&report, observed)
                } else {
                    kiro::import(&report, observed)
                });
                ui.ctx().request_repaint();
            } else {
                self.begin(ui.ctx().clone());
            }
        }
        if let Some(task) = &self.task {
            ui.label(if task.cancelled.load(Ordering::Relaxed) {
                "Finishing the previous check…"
            } else {
                "Checking…"
            });
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
        match &self.result {
            Some(Ok(snapshot)) => {
                let mut cards = Vec::new();
                display(
                    ui,
                    snapshot,
                    color,
                    import_report,
                    hub,
                    benchmark.then_some(&mut cards),
                );
                if benchmark && self.reported_accounts.as_ref() != Some(&cards) {
                    self.reported_accounts = Some(cards.clone());
                    emit_benchmark(BenchmarkEvent::ToolAccountCards { cards });
                }
            }
            Some(Err(error)) => {
                ui.label(error.message());
            }
            None => (),
        }
    }
}

fn check(source: Source, key: &str, team: &Team, cancel: &AtomicBool) -> Result<Snapshot, Error> {
    if source == Source::AlibabaTeam {
        return alibaba_team::check(cancel);
    }
    check_api_with(source, key, team, cancel, |host, route, headers| {
        if route == FACTORY_IDENTITY {
            return http::request_bounded(
                host,
                443,
                route,
                http::Method::Get,
                headers,
                http::RESPONSE_LIMIT,
                2_000,
            );
        }
        http::request(
            host,
            443,
            route,
            http::Method::Get,
            headers,
            http::RESPONSE_LIMIT,
        )
    })
}

#[derive(serde::Deserialize)]
struct TeamAccountsFixture {
    projects: [TeamProjectFixture; 2],
}

#[derive(serde::Deserialize)]
struct TeamProjectFixture {
    organization: String,
    project: String,
    quota: serde_json::Value,
}

impl TeamAccountsFixture {
    fn read(self) -> Result<Snapshot, Error> {
        let [first, second] = self.projects;
        let check = |fixture: TeamProjectFixture| {
            let team = Team {
                organization: fixture.organization,
                project: fixture.project,
            };
            let payload = serde_json::to_vec(&fixture.quota).map_err(|_| Error::Invalid)?;
            check_api_with(
                Source::ZaiTeam,
                "fixture-key",
                &team,
                &AtomicBool::new(false),
                |_, _, _| Ok(payload.clone()),
            )
        };
        let mut snapshot = check(first)?;
        snapshot.rows.extend(check(second)?.rows);
        Ok(snapshot)
    }
}

#[derive(serde::Deserialize)]
struct QoderAccountsFixture {
    qoder: [QoderAccountFixture; 2],
}

#[derive(serde::Deserialize)]
struct QoderAccountFixture {
    url: String,
    quota: serde_json::Value,
}

impl QoderAccountsFixture {
    fn read(self) -> Result<Snapshot, Error> {
        let [global, cn] = self.qoder;
        let check = |fixture: QoderAccountFixture| {
            let payload = serde_json::to_vec(&fixture.quota).map_err(|_| Error::Invalid)?;
            web::Provider::Qoder.check_with(
                "session=fixture",
                &fixture.url,
                &AtomicBool::new(false),
                |_, _, _, _| Ok(payload.clone()),
            )
        };
        let mut snapshot = check(global)?;
        snapshot.rows.extend(check(cn)?.rows);
        Ok(snapshot)
    }
}

#[derive(serde::Deserialize)]
struct CommandCodeAccountsFixture {
    commandcode: [CommandCodeAccountFixture; 2],
}

#[derive(serde::Deserialize)]
struct CommandCodeAccountFixture {
    quota: serde_json::Value,
    subscription: serde_json::Value,
}

impl CommandCodeAccountsFixture {
    fn read(self) -> Result<Snapshot, Error> {
        let [first, second] = self.commandcode;
        let check = |fixture: CommandCodeAccountFixture| {
            web::Provider::CommandCode.check_with(
                "commandcode_prod_.session_token=fixture-command",
                "",
                &AtomicBool::new(false),
                |_, route, _, _| {
                    let body = match route {
                        web::COMMAND_CODE_CREDITS => &fixture.quota,
                        web::COMMAND_CODE_SUBSCRIPTION => &fixture.subscription,
                        _ => return Err(http::Error::Transport),
                    };
                    serde_json::to_vec(body).map_err(|_| http::Error::Transport)
                },
            )
        };
        let mut snapshot = check(first)?;
        snapshot.rows.extend(check(second)?.rows);
        Ok(snapshot)
    }
}

#[derive(serde::Deserialize)]
struct WorkBuddyAccountsFixture {
    workbuddy: [serde_json::Value; 2],
}

impl WorkBuddyAccountsFixture {
    fn read(self) -> Result<Snapshot, Error> {
        let [cn, international] = self.workbuddy;
        let check = |provider: web::Provider, quota: serde_json::Value| {
            let payload = serde_json::to_vec(&quota).map_err(|_| Error::Invalid)?;
            provider.check_with(
                "workbuddy-fixture-token",
                "",
                &AtomicBool::new(false),
                |_, _, _, _| Ok(payload.clone()),
            )
        };
        let mut snapshot = check(web::Provider::WorkBuddyCn, cn)?;
        snapshot
            .rows
            .extend(check(web::Provider::WorkBuddyInternational, international)?.rows);
        Ok(snapshot)
    }
}

#[derive(serde::Deserialize)]
struct FactoryAccountsFixture {
    factory: [FactoryAccountFixture; 2],
}

#[derive(serde::Deserialize)]
struct FactoryAccountFixture {
    quota: serde_json::Value,
    profile: serde_json::Value,
}

impl FactoryAccountsFixture {
    fn read(self) -> Result<Snapshot, Error> {
        let [first, second] = self.factory;
        let check = |account: FactoryAccountFixture| {
            check_api_with(
                Source::Factory,
                "factory-fixture-key",
                &Team::default(),
                &AtomicBool::new(false),
                |_, route, _| {
                    let data = if route == FACTORY_IDENTITY {
                        &account.profile
                    } else {
                        &account.quota
                    };
                    serde_json::to_vec(data).map_err(|_| http::Error::Transport)
                },
            )
        };
        let mut snapshot = check(first)?;
        snapshot.rows.extend(check(second)?.rows);
        Ok(snapshot)
    }
}

fn check_api_with(
    source: Source,
    key: &str,
    team: &Team,
    cancel: &AtomicBool,
    mut request: impl FnMut(&str, &str, &[(&str, &str)]) -> Result<Vec<u8>, http::Error>,
) -> Result<Snapshot, Error> {
    if source == Source::ZaiTeam && !team.valid() {
        return Err(Error::Invalid);
    }
    let mut request_for = |host: &str, route: &str, key: &str| {
        let bearer = Zeroizing::new(format!("Bearer {key}"));
        let mut headers = vec![
            ("Authorization", bearer.as_str()),
            ("Accept", "application/json"),
        ];
        if source == Source::ZaiTeam {
            headers.extend([
                ("bigmodel-organization", team.organization.as_str()),
                ("bigmodel-project", team.project.as_str()),
            ]);
        }
        if route == FACTORY_IDENTITY {
            headers.extend([
                ("Origin", "https://app.factory.ai"),
                ("Referer", "https://app.factory.ai/"),
                ("x-factory-client", "web-app"),
            ]);
        }
        request(host, route, &headers)
    };
    let mut snapshot = check_with(
        source,
        key,
        cancel,
        |host, route, key| {
            request_for(host, route, key).map_err(|error| match (source, error) {
                // MiniMax answers a key from its other region this way.
                (
                    Source::MiniMax
                    | Source::MiniMaxCn
                    | Source::MiniMaxBalance
                    | Source::MiniMaxBalanceCn,
                    http::Error::Status(400),
                ) => http::Error::Status(401),
                (_, error) => error,
            })
        },
        cli::check,
    )?;
    let account = match source {
        Source::ZaiTeam => {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Unavailable);
            }
            Some(AccountIdentity::from_verified_parts(
                AccountProvider::ZaiTeam,
                &[&team.organization, &team.project],
            ))
        }
        Source::Factory if !snapshot.rows.is_empty() && !cancel.load(Ordering::Relaxed) => {
            request_for(FACTORY_HOST, FACTORY_IDENTITY, key)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                .and_then(|body| {
                    let profile = &body["userProfile"];
                    let id = web::verified_provider_id(&profile["id"])
                        .or_else(|| web::verified_provider_id(&profile["workosUser"]["id"]))?;
                    Some(AccountIdentity::from_verified_parts(
                        AccountProvider::Factory,
                        &[&id],
                    ))
                })
        }
        _ => None,
    };
    snapshot.rows = readings::identify(snapshot.rows, account);
    Ok(snapshot)
}

fn check_with(
    source: Source,
    key: &str,
    cancel: &AtomicBool,
    request: impl FnOnce(&str, &str, &str) -> Result<Vec<u8>, http::Error>,
    run_cli: impl FnOnce(Source, &AtomicBool) -> Result<Vec<u8>, Error>,
) -> Result<Snapshot, Error> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Unavailable);
    }
    let bytes = if let Some((host, route, _)) = source.endpoint() {
        if !source.accepts_key(key) {
            return Err(Error::Unauthorized);
        }
        request(host, route, key)?
    } else if source.local_command().is_some() {
        run_cli(source, cancel)?
    } else {
        return Err(Error::Unavailable);
    };
    readings::parse(source, &bytes, Utc::now())
}

fn ordered_rows(
    rows: &[Reading],
    rank: impl Fn(&AccountIdentity) -> Option<usize>,
) -> Vec<&Reading> {
    let mut ordered: Vec<_> = rows.iter().collect();
    ordered.sort_by_key(|row| row.account.as_ref().and_then(&rank).unwrap_or(usize::MAX));
    ordered
}

fn display(
    ui: &mut Ui,
    snapshot: &Snapshot,
    color: egui::Color32,
    reset_in_utc: bool,
    hub: &mut HubReceiver,
    mut cards: Option<&mut Vec<String>>,
) {
    let now = Utc::now();
    let expires = snapshot.observed + FRESH_FOR;
    if now >= expires {
        ui.label("This reading has expired. Check again for current values.");
        return;
    }
    let local = |time: chrono::DateTime<Utc>| {
        time.with_timezone(&Local)
            .format("%b %e, %H:%M %Z")
            .to_string()
    };
    ui.label(format!("Checked {}", local(snapshot.observed)));
    if snapshot.spending_enabled == Some(false) {
        ui.label("The provider reports that spending is unavailable.");
    }
    if let Some(plan) = &snapshot.plan {
        ui.label(format!("Plan: {plan}"));
    }
    for notice in &snapshot.notices {
        ui.label(*notice);
    }
    let mut redraw_at = expires;
    let mut previous = None;
    for row in ordered_rows(&snapshot.rows, |account| hub.provider_rank(account)) {
        ui.separator();
        if row.account.as_ref() != previous
            && let Some(account) = &row.account
        {
            let label = hub.provider_label(account.provider, &account.key);
            if let Some(cards) = cards.as_mut() {
                cards.push(label.unwrap_or(&row.label).to_owned());
            }
            if let Some(label) = label {
                ui.heading(limit_settings::account_label(ui.ctx(), label));
            }
            hub.provider_label_ui(ui, account);
        }
        previous = row.account.as_ref();
        ui.strong(&row.label);
        if row.resets_at.is_some_and(|reset| reset <= now) {
            ui.label("Window ended. Check again for current values.");
            continue;
        }
        match &row.amount {
            Amount::Used(used) => {
                let (percent, word) =
                    limit_settings::shown(*used, limit_settings::show_used(ui.ctx()));
                // The text sits above the bar because a brand color can hide it.
                ui.label(format!("{percent:.1}% {word}"));
                let key = (row.account.as_ref().map(|account| &account.key), &row.label);
                usage_bar(ui, key, percent, 100.0, color);
            }
            Amount::Unlimited => {
                ui.label("Unlimited");
            }
            Amount::NoKeyCap => {
                ui.label("No key-specific cap");
            }
            Amount::QuotaUnits(total) => {
                ui.label(format!("{total} quota units"));
            }
            Amount::Balance { currency, total } => {
                ui.label(format!("{currency} {total}"));
            }
        }
        if let Some(reset) = row.resets_at {
            let reset_label = if reset_in_utc {
                reset.format("%b %e, %H:%M UTC").to_string()
            } else {
                local(reset)
            };
            ui.small(format!("Resets {reset_label}"));
            redraw_at = redraw_at.min(reset);
        }
        if let Some(minutes) = row.minutes {
            ui.small(format!("{minutes} minutes"));
        }
        if let Some(detail) = &row.detail {
            ui.small(detail);
        }
    }
    if let Ok(remaining) = (redraw_at - now).to_std() {
        ui.ctx().request_repaint_after(remaining);
    }
}
