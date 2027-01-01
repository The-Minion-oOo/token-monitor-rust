mod alibaba_team;
pub(super) mod cli;
mod cline;
mod copilot;
mod guide;
mod hermes;
mod kiro;
mod minimax_code;
mod opencode_local;
mod readings;
mod renew;
mod sign_in;
#[cfg(test)]
mod tests;
mod third_party;
mod typesafe;
mod web;

use crate::desktop_locale::{fill, phrase};
use crate::desktop_look::rows;
use chrono::{TimeDelta, Utc};
use eframe::egui::{self, Ui};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use std::{
    path::{Path, PathBuf},
    process::Command,
};
use zeroize::{Zeroize, Zeroizing};

use super::agy_accounts;
use super::http;
use super::hub_receiver::{AccountIdentity, AccountProvider};
use super::limit_checks::{Failure, Job, Origin};
use super::limit_credentials::renewals::Renewals;
use super::limit_readings::{Quota, State, Status};
pub(super) use readings::money;
use readings::{Reading, Snapshot};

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
    OpenCodeLocal,
    OpenRouterKey,
    OpenRouterCredits,
    Ollama,
    Vercel,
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
    MiniMaxCode(minimax_code::Region),
    Kimi,
    Cline,
    Copilot,
    Kiro,
    KiroReport,
    TypeSafeReport,
    MimoBalance,
    MimoPlanCn,
    ZaiGlobal,
    ZaiChina,
    ZaiTeam,
    Antigravity,
    Grok,
    Hermes,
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

/// An amount of credits as the readings write it.
pub(super) fn credits(amount: f64) -> f64 {
    readings::shown(amount)
}

/// The estimate from the messages OpenCode saved on this computer.
pub(super) const OPENCODE_LOCAL: &str = "opencode-local";
/// Its session can be the same account as a saved key of OpenCode Go.
pub(super) const OPENCODE_CONSOLE: &str = "opencode-console";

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

/// Clears away what a check left when the app ended before it.
pub(super) fn clean_up() {
    copilot::clean_up(&std::env::temp_dir(), std::time::SystemTime::now());
}

/// The id and label of a check.
pub(super) fn provider(id: &str) -> Option<(&'static str, &'static str)> {
    Provider::find(id).map(|provider| (provider.id, provider.label))
}

#[cfg(test)]
pub(super) fn ids() -> Vec<&'static str> {
    PROVIDERS.iter().map(|provider| provider.id).collect()
}

pub(super) fn reads_a_cli(id: &str) -> bool {
    Provider::find(id).is_some_and(|provider| provider.source.local_command().is_some())
}

/// Whether the CLI of a tool with local usage is on this computer. Volcengine and
/// Alibaba Cloud have no local usage to find, so a new profile leaves them off.
pub(super) fn installed(id: &str) -> bool {
    match id {
        "antigravity" => cli::executable("agy").is_some(),
        "grok" => cli::executable("grok").is_some(),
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
pub(super) fn credential_action(id: &str, status: Status) -> Option<&'static str> {
    let source = Provider::find(id)?.source;
    let key = source.endpoint().is_some() || source == Source::Copilot;
    match status {
        Status::ClineSignedOut if source == Source::Cline => Some("Open Cline"),
        Status::NotSetUp if source == Source::Grok => Some("Run grok login"),
        Status::SignedOut | Status::Rejected if source == Source::Grok => Some("Re-login"),
        Status::NotSetUp | Status::SignedOut if source == Source::Kiro => {
            Some("Run kiro-cli login")
        }
        Status::NotSetUp | Status::SignedOut if source == Source::Ark => {
            Some("Check arkcli login and plan")
        }
        // The two reports are pasted each time, and a CLI has its own sign-in.
        _ if matches!(source, Source::KiroReport | Source::TypeSafeReport) => None,
        _ if source.local_command().is_some() => None,
        Status::NotSetUp if source == Source::Hermes => Some("Run hermes auth add nous"),
        // These renew their own sign-in.
        Status::SignedOut if source == Source::Hermes => Some("Open Hermes"),
        Status::SignedOut if matches!(source, Source::MiniMaxCode(_)) => Some("Open MiniMax Code"),
        Status::Rejected if key => Some("Update API key"),
        Status::Rejected => Some("Update credential"),
        Status::NotSetUp if key => Some("Add API key"),
        Status::NotSetUp => Some("Add credential"),
        _ => None,
    }
}

/// One background check. A saved credential is decrypted here, on the check's own thread.
pub(super) fn check_in_background(job: &Job, renewals: &Renewals) -> Result<Quota, Failure> {
    let provider = Provider::find(job.wanted.check).ok_or(Status::NotSetUp)?;
    let source = provider.source;
    let read = |credential: &Credential| source.check(credential, &job.cancelled);
    let snapshot = match &job.wanted.origin {
        Origin::Codex(_) => return Err(Status::NotSetUp.into()),
        Origin::Cli if source == Source::OpenCodeLocal => opencode_local::check(&job.cancelled)?,
        Origin::Cli if source.local_command().is_none() => return Err(Status::NotSetUp.into()),
        Origin::Cli => read(&Credential::default())?,
        Origin::Agy(account) => check_agy(cli::executable("agy"), account, &job.cancelled)?,
        Origin::Saved(record) => {
            let credential = renewals.open(record).map_err(|error| match error.kind() {
                std::io::ErrorKind::InvalidData => Status::Rejected,
                std::io::ErrorKind::PermissionDenied if cfg!(unix) => Status::Locked,
                _ => Status::Unavailable,
            })?;
            renew::check(source, record, &credential, renewals, &job.cancelled, read)
                .map_err(|error| saved_failure(source, error))?
        }
        Origin::SignIn => {
            let credential = sign_in::read(source)?;
            let snapshot = check_sign_in(&credential, job.refused, read)
                .map_err(|failure| sign_in_failure(source, &credential, failure))?;
            let spends =
                |row: &Reading| row.spend.as_ref().is_some_and(|own| own.counter.is_some());
            let sign_in = snapshot.rows.iter().any(spends);
            let mut quota = snapshot.quota(provider.id, job.max_age);
            quota.sign_in = sign_in.then(|| credential.fingerprint());
            return Ok(quota);
        }
    };
    Ok(snapshot.quota(provider.id, job.max_age))
}

fn sign_in_failure(source: Source, credential: &Credential, mut failure: Failure) -> Failure {
    if source == Source::Cline && failure.status == Status::SignedOut {
        // Cline's app sessions use a WorkOS token. Its API keys use the same check.
        failure.status = if credential.key.starts_with("workos:") {
            Status::ClineSignedOut
        } else {
            Status::Rejected
        };
    }
    failure
}

/// Asks with a credential before it is saved. The credential comes back, because a token that
/// had ended was renewed.
pub(super) fn try_out(
    check: &str,
    credential: Credential,
    cancelled: &AtomicBool,
) -> (Credential, Result<(), Status>) {
    let Some(Provider { source, .. }) = Provider::find(check) else {
        return (credential, Err(Status::Unavailable));
    };
    let read = |credential: &Credential| source.check(credential, cancelled);
    let (credential, result) = renew::try_out(*source, credential, cancelled, read);
    let result = result.map(|_| ());
    (
        credential,
        result.map_err(|error| saved_failure(*source, error).status),
    )
}

fn saved_failure(source: Source, error: Error) -> Failure {
    match (error, source) {
        (Error::Unauthorized, _) => Status::Rejected.into(),
        // An ended web session is sent to the sign-in page.
        (Error::Redirected, Source::Web(_)) => Status::Rejected.into(),
        // OpenCode answers this way without a Go plan or access to a workspace.
        (Error::Forbidden, Source::OpenCode) => error.into(),
        (Error::Forbidden, Source::Web(web::Provider::OpenCodeConsole)) => Failure {
            no_plan: true,
            ..Status::Unavailable.into()
        },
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
    Provider::new(
        "claude-web",
        "Claude web",
        Source::Web(web::Provider::Claude),
    ),
    Provider::new("cursor", "Cursor", Source::Web(web::Provider::Cursor)),
    Provider::new("deepseek", "DeepSeek", Source::DeepSeek),
    Provider::new(
        "deepseek-web",
        "DeepSeek web tools",
        Source::Web(web::Provider::DeepSeek),
    ),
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
    Provider::new("grok-cli", "Grok CLI", Source::Grok),
    Provider::new("hermes", "Hermes Agent", Source::Hermes),
    Provider::new("gemini", "Gemini app", Source::Web(web::Provider::Gemini)),
    Provider::new("kimi", "Kimi Code", Source::Kimi),
    Provider::new("kimi-web", "Kimi web", Source::Web(web::Provider::Kimi)),
    Provider::new("kiro-cli", "Kiro CLI", Source::Kiro),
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
        "minimax-code",
        "MiniMax Code",
        Source::MiniMaxCode(minimax_code::Region::Global),
    ),
    Provider::new(
        "minimax-code-cn",
        "MiniMax Code (China)",
        Source::MiniMaxCode(minimax_code::Region::China),
    ),
    Provider::new(
        "mistral",
        "Mistral Vibe console",
        Source::Web(web::Provider::MistralVibe),
    ),
    Provider::new("muse", "Muse Code", Source::Muse),
    Provider::new("muse-web", "Muse web", Source::Web(web::Provider::Muse)),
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
    Provider::new(OPENCODE_LOCAL, "OpenCode Go", Source::OpenCodeLocal),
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
    Provider::new("vercel", "Vercel AI Gateway", Source::Vercel),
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
        "openai-credits",
        "OpenAI API credits",
        Source::Web(web::Provider::OpenAi),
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
pub(super) enum Error {
    Unavailable,
    Invalid,
    MissingCli,
    OldCli,
    CopilotCliVersion,
    KiroReport,
    TypeSafeReport,
    TypeSafeUsage,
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
    ClineSignedOut,
    AppSessionEncrypted,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self {
            wait: match error {
                Error::ThrottledFor(wait) => Some(wait),
                _ => None,
            },
            no_plan: error == Error::Forbidden,
            ..error.status().into()
        }
    }
}

impl Error {
    fn status(self) -> Status {
        match self {
            Self::Unauthorized | Self::CliSignedOut => Status::SignedOut,
            Self::ClineSignedOut => Status::ClineSignedOut,
            Self::AppSessionEncrypted => Status::AppSessionEncrypted,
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
            Self::MissingCli => "The supported CLI was not found on your PATH.",
            Self::OldCli => "Update the CLI to a version with a supported usage command.",
            Self::CopilotCliVersion => "This quota check uses GitHub Copilot CLI 1.0.125.",
            Self::KiroReport => {
                "Paste the Kiro plan header and its credits line from one usage report."
            }
            Self::TypeSafeReport => "Paste one TypeSafe billing response with a balance and spend.",
            Self::TypeSafeUsage => "Paste a valid TypeSafe hourly usage response up to 512 KiB.",
            Self::CliFailed => "The usage command failed. Check that you are signed in to the CLI.",
            Self::CliSignedOut => "Sign in to Ark CLI or select an authenticated profile first.",
            Self::Timeout => "The usage command timed out.",
            Self::NoSignIn => "No sign-in was found on this computer.",
            Self::ClineSignedOut => "Open Cline",
            Self::AppSessionEncrypted => "Encrypted by app",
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
            Self::Cline => (cline::HOST, cline::PLAN, "ClinePass API key"),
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
            Self::Vercel => (http::VERCEL, "/v1/credits", "AI Gateway API key"),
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
            Self::Grok => Some("grok usage --json"),
            Self::Kiro => Some("kiro-cli chat --no-interactive /usage"),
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
                request
                    .ok_or(Error::Invalid)?
                    .check(key, credential.extra_requests, cancel)
            }
            Self::Copilot => copilot::check(key, cancel),
            Self::Hermes => hermes::check(key, cancel),
            Self::Kiro => kiro::check(cancel),
            Self::MiniMaxCode(region) => minimax_code::check(key, region, cancel),
            _ => check(self, credential, cancel),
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
    #[serde(default)]
    extra_requests: bool,
}

impl Credential {
    pub(super) fn new(key: String, workspace: String) -> Self {
        let mut credential = Self::default();
        credential.key = key;
        credential.workspace = workspace;
        credential
    }

    /// What the usage sync gives the scanner, if this is a sign-in for Cursor.
    pub(super) fn cursor_token(&self) -> Option<Zeroizing<String>> {
        web::cursor_token(&self.key)
    }

    fn fits(&self, source: Source) -> bool {
        match source {
            Source::Web(web) => web.configured(&self.key, &self.workspace),
            Source::ThirdParty(mode) => {
                valid_key(&self.key) && self.third_party.request(mode).is_some()
            }
            Source::ZaiTeam => source.accepts_key(&self.key) && self.team.valid(),
            Source::Copilot | Source::Hermes | Source::MiniMaxCode(_) => {
                source.accepts_key(&self.key)
            }
            _ => source.endpoint().is_some() && source.accepts_key(&self.key),
        }
    }

    /// Tells one sign-in from the next without keeping it.
    fn fingerprint(&self) -> [u8; 32] {
        let mut hash = Sha256::new();
        for part in [&self.key, &self.workspace, &self.team.organization] {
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

/// How long a pasted report counts as current.
const REPORT_AGE: TimeDelta = TimeDelta::minutes(5);
const FACTORY_HOST: &str = "api.factory.ai";
const FACTORY_IDENTITY: &str = "/api/app/auth/me";
const MAX_KEY_LENGTH: usize = 8192;

/// A token in an answer, which is wiped after its use.
#[derive(Default, Deserialize)]
#[serde(from = "String")]
struct Token(Zeroizing<String>);

impl From<String> for Token {
    fn from(token: String) -> Self {
        Self(Zeroizing::new(token.trim().into()))
    }
}

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= MAX_KEY_LENGTH
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._~+/=".contains(&byte))
}

/// The usage reports that are pasted, because no check can read them. Nothing of the text
/// is kept but its reading.
#[derive(Default)]
pub(super) struct Reports {
    text: Zeroizing<String>,
    typesafe_usage: Zeroizing<String>,
    readings: Vec<Quota>,
    error: Option<&'static str>,
}

#[derive(Clone, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
struct Team {
    organization: String,
    project: String,
}

fn valid_id(id: &str) -> bool {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte);
    !id.is_empty() && id.len() <= 128 && id.bytes().all(plain)
}

impl Team {
    fn valid(&self) -> bool {
        valid_id(&self.organization) && valid_id(&self.project)
    }

    fn ui(&mut self, ui: &mut Ui) {
        for (title, value) in [
            ("Organization ID", &mut self.organization),
            ("Project ID", &mut self.project),
        ] {
            rows::field(ui, title, rows::text_edit(value).char_limit(128));
        }
    }
}

/// The instructions, the field and the button of a report that is pasted.
pub(super) fn report(id: &str) -> Option<[&'static str; 3]> {
    match Provider::find(id)?.source {
        Source::KiroReport => Some([
            "Paste the plan and credits from Kiro’s interactive /usage report. The text is read on this computer.",
            "Kiro usage report",
            "Import usage report",
        ]),
        Source::TypeSafeReport => Some([
            "Paste the billing JSON from your selected TypeSafe organization. The report is read on this computer.",
            "TypeSafe billing JSON",
            "Import billing report",
        ]),
        _ => None,
    }
}

impl Reports {
    /// Returns whether a report was imported.
    pub(super) fn ui(&mut self, ui: &mut Ui, id: &str) -> bool {
        let Some([instructions, label, action]) = report(id) else {
            return false;
        };
        rows::note(ui, instructions);
        let edit = egui::TextEdit::multiline(&mut *self.text).desired_rows(4);
        private_field(ui, ("limit-report", id), label, edit, MAX_KEY_LENGTH);
        if id == "typesafe" {
            let instruction = "For token counts, paste the hourly usage JSON from the same TypeSafe organization.";
            rows::note(ui, phrase(ui, instruction));
            let edit = egui::TextEdit::multiline(&mut *self.typesafe_usage).desired_rows(4);
            private_field(
                ui,
                "typesafe-hourly-usage",
                "TypeSafe hourly usage JSON (optional)",
                edit,
                typesafe::MAX_USAGE_BYTES,
            );
        }
        let ready = !self.text.trim().is_empty();
        let import = egui::Button::new(phrase(ui, action));
        let imported = ui.add_enabled(ready, import).clicked() && self.apply_import(id, Utc::now());
        if let Some(error) = self.error {
            rows::note(ui, error);
        }
        imported
    }

    fn apply_import(&mut self, id: &str, now: chrono::DateTime<Utc>) -> bool {
        let text = std::mem::take(&mut self.text);
        let usage = std::mem::take(&mut self.typesafe_usage);
        let snapshot = if text.len() > MAX_KEY_LENGTH {
            Err("The usage report exceeds 8 KiB.")
        } else if id == "typesafe" {
            typesafe::import(&text, &usage, now).map_err(Error::message)
        } else {
            kiro::import(&text, now).map_err(Error::message)
        };
        self.error = snapshot.as_ref().err().copied();
        if let Ok(snapshot) = snapshot {
            self.keep(id, &snapshot);
            true
        } else {
            false
        }
    }

    fn keep(&mut self, id: &str, snapshot: &Snapshot) {
        let quota = snapshot.quota(id, REPORT_AGE);
        self.readings
            .retain(|known| known.provider != quota.provider);
        self.readings.push(quota);
    }

    /// Clears what was typed when Settings closes.
    pub(super) fn close(&mut self) {
        self.text.zeroize();
        self.typesafe_usage.zeroize();
        self.error = None;
    }

    pub(super) fn states(&self) -> impl Iterator<Item = State> + '_ {
        self.readings.iter().map(|quota| State {
            provider: quota.provider,
            status: Status::Ready,
            quota: Some(quota.clone()),
            account: None,
            signed_in: false,
        })
    }

    /// The name of each account of a fixture, in the order the page shows them.
    pub(super) fn account_names(&self, accounts: &[super::limits_view::Account]) -> Vec<String> {
        let kept = |provider| self.readings.iter().any(|quota| quota.provider == provider);
        let own = accounts.iter().filter(|own| kept(own.provider));
        own.filter_map(|own| {
            let window = own.quota.as_ref()?.windows.first()?;
            Some(own.name.clone().unwrap_or_else(|| window.label.clone()))
        })
        .collect()
    }

    pub(super) fn benchmark_accounts(&mut self, fixture: &str) {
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
        } else if let Ok(cline) = serde_json::from_str::<cline::AccountsFixture>(fixture) {
            (Source::Cline, cline.read())
        } else if let Ok(typesafe) = serde_json::from_str::<typesafe::AccountsFixture>(fixture) {
            (Source::TypeSafeReport, typesafe.read())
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
        let provider = PROVIDERS.iter().find(|provider| provider.source == source);
        if let (Some(provider), Ok(snapshot)) = (provider, result) {
            self.readings.clear();
            self.keep(provider.id, &snapshot);
        }
    }

    /// The account of a row in the fixture.
    pub(super) fn benchmark_identity(&self, row: usize) -> Option<&AccountIdentity> {
        let quota = self.readings.first()?;
        let account = quota.accounts.get(quota.windows.get(row)?.owner)?;
        account.key.as_ref()
    }
}

/// A field for text that must not stay in egui's undo history.
fn private_field(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    edit: egui::TextEdit<'_>,
    max_bytes: usize,
) -> egui::Response {
    let mut field = edit
        .id_salt(id)
        .char_limit(max_bytes + 1)
        .hint_text(label)
        .desired_width(f32::INFINITY)
        .margin(egui::Margin::symmetric(8, 6))
        .show(ui);
    field.state.clear_undoer();
    field.state.store(ui.ctx(), field.response.id);
    let response = field.response.response;
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, label));
    response
}

/// The fields of a check's credential. The key is hidden while it is typed, and a saved
/// one never comes back here.
pub(super) fn credential_ui(ui: &mut Ui, id: &str, credential: &mut Credential) {
    let Some(source) = Provider::find(id).map(|provider| provider.source) else {
        return;
    };
    guide::ui(ui, id);
    let label = match source {
        Source::Copilot => "GitHub Copilot user token",
        Source::ThirdParty(mode) => {
            credential.third_party.ui(ui, mode);
            mode.key_label()
        }
        Source::Web(web) => {
            if let Some((label, limit)) = web.scope_field() {
                let edit = rows::text_edit(&mut credential.workspace).char_limit(limit);
                rows::field(ui, label, edit);
            }
            web.input_label()
        }
        _ => {
            if source == Source::ZaiTeam {
                credential.team.ui(ui);
            }
            source.endpoint().map_or("", |(_, _, label)| label)
        }
    };
    let edit = egui::TextEdit::singleline(&mut credential.key).password(true);
    private_field(ui, ("limit-key", id), label, edit, MAX_KEY_LENGTH);
    let extra = match source {
        Source::Cline => Some("Read credit balance and spending"),
        Source::ZaiGlobal | Source::ZaiChina => Some("Check cash balance"),
        Source::ThirdParty(third_party::Mode::NewApiAccount | third_party::Mode::Sub2Api) => {
            Some("Fetch spending history")
        }
        Source::Web(web::Provider::StepFun) => Some("Renew expired sign-ins"),
        _ => None,
    };
    if let Some(label) = extra {
        rows::switch_row(ui, label, &mut credential.extra_requests);
    }
    if source == Source::Web(web::Provider::Claude) {
        let text = "Without an organization, every one of this sign-in is shown.";
        rows::note(ui, phrase(ui, text));
    }
    if source == Source::Web(web::Provider::OpenAi) {
        let text = "On the billing page, open the developer tools of your browser (F12) and reload. Choose the request credit_grants under Network. Copy the values of Authorization and OpenAI-Organization from its request headers. This is a session of the website, not an API key, so paste it again when it has expired.";
        rows::note(ui, phrase(ui, text));
        let page = phrase(ui, "OpenAI billing page ↗");
        ui.hyperlink_to(egui::RichText::new(page).small(), web::OPENAI_BILLING);
    }
    if let Source::Web(web) = source
        && let Some(cookies) = web::missing_cookies(web, &credential.key)
    {
        let text = "The Cookie value is missing {cookies}. Copy the complete Cookie value from Request Headers and paste it once.";
        rows::note(ui, fill(ui, text, &[("cookies", &cookies)]));
    }
    if matches!(source, Source::Web(web) if web.sends_every_cookie()) {
        let text = "It isn't known which cookies this check needs, so every one you paste is saved and sent.";
        rows::note(ui, phrase(ui, text));
    }
    let host = match (source, destination(id, credential)) {
        (Source::ThirdParty(mode), _) => {
            let request = credential.third_party.request(mode);
            request.map(|request| request.origin().to_string())
        }
        (Source::Web(web), _) => web.host(&credential.workspace).map(Into::into),
        (Source::Copilot, _) => Some("github.com".into()),
        _ => source.endpoint().map(|(host, _, _)| host.into()),
    };
    if let Some(host) = host {
        let text = "Encrypted for you on this computer and sent only to {host}.";
        rows::note(ui, fill(ui, text, &[("host", &host)]));
    }
}

/// Where a reading of this check comes from.
pub(super) fn source_name(id: &str) -> &'static str {
    match Provider::find(id).map(|provider| provider.source) {
        Some(Source::Copilot | Source::Hermes | Source::MiniMaxCode(_)) => "OAuth",
        Some(Source::KiroReport | Source::TypeSafeReport | Source::OpenCodeLocal) | None => "Local",
        Some(source) if source.local_command().is_some() => "CLI",
        Some(Source::Web(_)) => "Web",
        Some(_) => "API",
    }
}

/// Whether a credential can be saved for this check.
pub(super) fn takes_credential(id: &str) -> bool {
    report(id).is_none()
        && Provider::find(id).is_some_and(|provider| {
            !matches!(
                provider.source,
                Source::Hermes | Source::MiniMaxCode(_) | Source::OpenCodeLocal
            ) && provider.source.local_command().is_none()
        })
}

/// Whether this check sends an API key and not a web session.
pub(super) fn takes_key(id: &str) -> bool {
    Provider::find(id).is_some_and(|provider| {
        matches!(provider.source, Source::Copilot | Source::ThirdParty(_))
            || provider.source.endpoint().is_some()
    })
}

fn check(source: Source, credential: &Credential, cancel: &AtomicBool) -> Result<Snapshot, Error> {
    if source == Source::AlibabaTeam {
        return alibaba_team::check(cancel);
    }
    if source == Source::Grok {
        let read = || readings::parse(source, &cli::check(source, cancel)?, Utc::now());
        return check_grok(sign_in::grok_account, read);
    }
    if source == Source::Antigravity {
        let _login = agy_accounts::reading();
        let exe = cli::executable("agy").ok_or(Error::MissingCli)?;
        return antigravity(&exe, None, cancel);
    }
    check_api_with(source, credential, cancel, |host, route, headers| {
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
        if source == Source::Cline && route != cline::PLAN {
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

fn antigravity(exe: &Path, home: Option<&Path>, cancel: &AtomicBool) -> Result<Snapshot, Error> {
    let report = cli::agy_usage(exe, home, cancel)?;
    let mut snapshot = readings::parse(Source::Antigravity, &report, Utc::now())?;
    let account = cli::antigravity_account(exe, home, cancel).unzip();
    snapshot.name = account.1;
    snapshot.rows = readings::identify(snapshot.rows, account.0);
    Ok(snapshot)
}

/// Reads one of several accounts of the Antigravity CLI. Without a folder of its own it is the
/// account that the CLI uses.
fn check_agy(
    exe: Option<PathBuf>,
    account: &agy_accounts::Profile,
    cancel: &AtomicBool,
) -> Result<Snapshot, Error> {
    let _login = agy_accounts::reading();
    let home = account.home.as_deref();
    if !account.has_login() {
        return Err(Error::Unauthorized);
    }
    let exe = exe.ok_or(Error::MissingCli)?;
    let mut snapshot = antigravity(&exe, home, cancel)?;
    match &snapshot.name {
        Some(name) if *name != account.email => return Err(Error::Unavailable),
        Some(_) => (),
        // The CLI couldn't say whose it is. Only its own reading surely is of the known account.
        None if home.is_some() => return Err(Error::Unavailable),
        None => {
            let own = cli::antigravity_identity(&account.email);
            snapshot.rows = readings::identify(snapshot.rows, Some(own));
            snapshot.name = Some(account.email.clone());
        }
    }
    // The CLI takes a login away that Google doesn't accept any more.
    if !account.has_login() {
        return Err(Error::Unauthorized);
    }
    Ok(snapshot)
}

/// Grok can sign in to another account while its command runs. The report doesn't say whose
/// it is, so it counts only when the account stayed the same.
fn check_grok(
    account: impl Fn() -> Result<AccountIdentity, Error>,
    read: impl FnOnce() -> Result<Snapshot, Error>,
) -> Result<Snapshot, Error> {
    let before = account()?;
    let mut snapshot = read()?;
    if account()? != before {
        return Err(Error::Unavailable);
    }
    snapshot.rows = readings::identify(snapshot.rows, Some(before));
    Ok(snapshot)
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
            let mut credential = Credential::new("fixture-key".into(), String::new());
            credential.team = team;
            check_api_with(
                Source::ZaiTeam,
                &credential,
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
                &Credential::new("factory-fixture-key".into(), String::new()),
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
    credential: &Credential,
    cancel: &AtomicBool,
    mut request: impl FnMut(&str, &str, &[(&str, &str)]) -> Result<Vec<u8>, http::Error>,
) -> Result<Snapshot, Error> {
    let key = &credential.key;
    let team = &credential.team;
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
        if source == Source::OpenCode && !team.organization.is_empty() {
            headers.push(("x-opencode-org-id", team.organization.as_str()));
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
    if source == Source::Cline {
        if !source.accepts_key(key) {
            return Err(Error::Unauthorized);
        }
        return cline::check(Utc::now(), cancel, credential.extra_requests, |route| {
            request_for(cline::HOST, route, key)
        });
    }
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
    );
    // An API key without a plan has only a balance. A refused key is refused for both.
    let cash = match source {
        Source::ZaiGlobal => Some("USD"),
        Source::ZaiChina => Some("CNY"),
        _ => None,
    };
    if credential.extra_requests
        && let (Some(currency), Some((host, ..))) = (cash, source.endpoint())
        && matches!(snapshot, Ok(_) | Err(Error::Invalid | Error::Unavailable))
        && !cancel.load(Ordering::Relaxed)
    {
        let route = "/api/biz/account/query-customer-account-report";
        let body = request_for(host, route, key).ok();
        let body = body.and_then(|body| serde_json::from_slice(&body).ok());
        if let Some(row) = body.and_then(|body| readings::cash(&body, currency)) {
            match &mut snapshot {
                Ok(snapshot) => snapshot.rows.push(row),
                Err(_) => {
                    snapshot = Ok(Snapshot {
                        rows: vec![row],
                        observed: Utc::now(),
                        spending_enabled: None,
                        plan: None,
                        notices: Vec::new(),
                        accounts: Vec::new(),
                        name: None,
                    });
                }
            }
        }
    }
    let mut snapshot = snapshot?;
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
