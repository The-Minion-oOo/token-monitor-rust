pub(super) mod claude;
mod muse;
mod parsers;
#[cfg(test)]
mod tests;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Datelike, Days, FixedOffset, Local, TimeZone, Utc};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{
    Error, Token, http,
    readings::{Snapshot, identify, person, plan_name},
};
use crate::windows::hub_receiver::{AccountIdentity, AccountProvider};

const MIMO_HOST: &str = "mimo.mi.com";
const MIMO_SESSION: &str = "mimo-mi-st_serviceToken";
const VIBE_USAGE: &str = "/api-ui/trpc/billing.vibeUsage?batch=1&input=%7B%220%22%3A%7B%22json%22%3Anull%2C%22meta%22%3A%7B%22values%22%3A%5B%22undefined%22%5D%2C%22v%22%3A1%7D%7D%7D";
pub(super) const COMMAND_CODE_CREDITS: &str = "/internal/billing/credits";
pub(super) const COMMAND_CODE_SUBSCRIPTION: &str = "/internal/billing/subscriptions";
const COMMAND_CODE_PHASE_MS: u32 = 1_000;
const WORKBUDDY_PAGE_SIZE: usize = 100;
const QODER_CREDITS_ROUTE: &str = "/api/v2/me/usages/big_model_credits";
const QODER_TEAM_ROUTE: &str = "/api/v1/me/organization-shared-usages/big_model_credits";
const TRAE_TOKEN_ROUTE: &str = "/cloudide/api/v3/common/GetUserToken";
const TRAE_SUMMARY_ROUTE: &str = "/trae/api/v2/pay/user_current_entitlement_list";

const OPENAI_CREDITS: &str = "/v1/dashboard/billing/credit_grants";
pub(super) const OPENAI_BILLING: &str =
    "https://platform.openai.com/settings/organization/billing/overview";
const DEEPSEEK_COST_ROUTE: &str = "/api/v0/usage/by_api_key/cost";
const KIMI_USAGE_ROUTE: &str = "/apiv2/kimi.gateway.billing.v1.BillingService/GetUsages";
const KIMI_PLAN_ROUTE: &str =
    "/apiv2/kimi.gateway.membership.v2.MembershipService/GetSubscriptionStats";
/// The plan only adds to the usage, so it isn't waited for as long.
const KIMI_PLAN_MS: u32 = 2_000;

// What the usage page of the Gemini app asks for.
const GEMINI_ROUTE: &str = "/_/BardChatUi/graphql/schemas/GEMINI_WEB_GRAPHQL/executeQuery";
const GEMINI_QUERY: &str = "2/5lDNmBrHIZkSoin7wYb4bP/STTnKMgWgTsrorauoKeg=";
const GEMINI_VARIABLES: &str = r#"{"g1Request":{"entrypoints":["GEMINI_USAGE_SETTINGS_UPGRADE_BANNER"]},"workspaceRequest":{"recommendationsForSurfaceRequests":[]},"includeUsageLimits":true}"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Provider {
    Claude,
    CommandCode,
    Cursor,
    DeepSeek,
    Devin,
    Gemini,
    Grok,
    Hark,
    Kimi,
    Manus,
    MimoConsole,
    MistralVibe,
    Muse,
    Notion,
    Ollama,
    OpenAi,
    OpenCodeConsole,
    OpenDesign,
    Qoder,
    StepFun,
    Trae,
    TraeBrowser,
    WorkBuddyCn,
    WorkBuddyInternational,
    Zed,
}

impl Provider {
    pub fn host(self, scope: &str) -> Option<&'static str> {
        Some(match self {
            Self::Claude => claude::HOST,
            Self::CommandCode => "api.commandcode.ai",
            Self::Cursor => "cursor.com",
            Self::DeepSeek => "platform.deepseek.com",
            Self::Devin => "app.devin.ai",
            Self::Gemini => "gemini.google.com",
            Self::Grok => "cli-chat-proxy.grok.com",
            Self::Hark => "hark.com",
            Self::Kimi => "www.kimi.com",
            Self::Manus => "api.manus.im",
            Self::MimoConsole => MIMO_HOST,
            Self::MistralVibe => "console.mistral.ai",
            Self::Muse => muse::HOST,
            Self::Notion => "app.notion.com",
            Self::Ollama => "ollama.com",
            Self::OpenAi => "api.openai.com",
            Self::OpenCodeConsole => "opencode.ai",
            Self::OpenDesign => "amr-api.open-design.ai",
            Self::Qoder => qoder_target(scope)?.0,
            Self::StepFun => "platform.stepfun.com",
            Self::Trae | Self::TraeBrowser => "api.trae.cn",
            Self::WorkBuddyCn => "copilot.tencent.com",
            Self::WorkBuddyInternational => "www.workbuddy.ai",
            Self::Zed => "cloud.zed.dev",
        })
    }

    pub fn input_label(self) -> &'static str {
        match self {
            Self::Claude => "Claude sessionKey cookie",
            Self::CommandCode => "Command Code dashboard Cookie",
            Self::Cursor => "WorkosCursorSessionToken cookie",
            Self::DeepSeek => "DeepSeek platform Authorization value",
            Self::Devin => "Devin web Authorization value",
            Self::Gemini => "Gemini usage page Cookie",
            Self::Grok => "Grok Build OAuth access token",
            Self::Hark => "Hark session token",
            Self::Kimi => "Kimi access token or kimi-auth Cookie",
            Self::Manus => "Manus session ID",
            Self::MimoConsole => "MiMo console Cookie",
            Self::MistralVibe => "Mistral Console session and CSRFTOKEN Cookie",
            Self::Muse => "muse.ai request Cookie",
            Self::Notion => "Notion token_v2",
            Self::Ollama => "Ollama session Cookie",
            Self::OpenAi => "OpenAI Platform Authorization value",
            Self::OpenCodeConsole => "OpenCode console Cookie",
            Self::OpenDesign => "OpenDesign API Cookie",
            Self::Qoder => "Qoder usage request Cookie",
            Self::StepFun => "StepFun Oasis-Token and Oasis-Webid Cookie",
            Self::Trae => "Trae CN access token",
            Self::TraeBrowser => "Trae CN dashboard request Cookie",
            Self::WorkBuddyCn => "WorkBuddy CN access token",
            Self::WorkBuddyInternational => "WorkBuddy International access token",
            Self::Zed => "Zed dashboard Cookie",
        }
    }

    pub fn scope_field(self) -> Option<(&'static str, usize)> {
        match self {
            Self::Claude => Some(("Organization (optional)", 128)),
            Self::Notion => Some(("Workspace ID", 36)),
            Self::Trae => Some(("Device ID (optional)", 128)),
            Self::Devin => Some(("Organization ID, name or address", 256)),
            Self::OpenAi => Some(("Organization ID", 128)),
            Self::OpenCodeConsole => Some(("Workspace ID or address (optional)", 256)),
            Self::WorkBuddyCn | Self::WorkBuddyInternational => {
                Some(("Enterprise ID/user ID (empty for a personal account)", 257))
            }
            Self::Gemini => Some(("Google account number (optional)", 4)),
            Self::Grok => Some(("Grok user ID", usize::MAX)),
            Self::Qoder => Some(("Qoder usage request URL", usize::MAX)),
            _ => None,
        }
    }

    pub fn configured(self, credential: &str, workspace: &str) -> bool {
        let valid_scope = match self {
            Self::Claude => claude::organization(workspace),
            Self::Notion => workspace_id(workspace).is_some(),
            Self::Devin => devin_organization(workspace).is_some(),
            Self::OpenCodeConsole => {
                workspace.trim().is_empty() || opencode_workspace(workspace).is_some()
            }
            Self::WorkBuddyCn | Self::WorkBuddyInternational => {
                workspace.trim().is_empty() || workbuddy_enterprise(workspace).is_some()
            }
            Self::Gemini => workspace.trim().is_empty() || google_account(workspace).is_some(),
            Self::Grok => grok_user_id(workspace).is_some(),
            Self::OpenAi => valid_id(workspace.trim()),
            Self::Trae => workspace.trim().is_empty() || valid_id(workspace.trim()),
            Self::Qoder => qoder_target(workspace).is_some(),
            _ => true,
        };
        valid_scope && session(self, credential).is_some()
    }

    pub fn check(
        self,
        credential: &str,
        workspace: &str,
        cancel: &AtomicBool,
    ) -> Result<Snapshot, Error> {
        if self == Self::Claude {
            return claude::check(credential, workspace, cancel).0;
        }
        if self == Self::Muse {
            let session = session(self, credential).ok_or(Error::Unauthorized)?;
            return muse::check(&session.header, cancel);
        }
        self.check_with(
            credential,
            workspace,
            cancel,
            |host, route, method, headers| {
                let phase = match route {
                    COMMAND_CODE_SUBSCRIPTION => COMMAND_CODE_PHASE_MS,
                    KIMI_PLAN_ROUTE => KIMI_PLAN_MS,
                    _ => return http::request(host, 443, route, method, headers, 512 * 1024),
                };
                let limit = http::RESPONSE_LIMIT;
                http::request_bounded(host, 443, route, method, headers, limit, phase)
            },
        )
    }

    pub(super) fn check_with(
        self,
        credential: &str,
        workspace: &str,
        cancel: &AtomicBool,
        mut request: impl FnMut(
            &str,
            &str,
            http::Method<'_>,
            &[(&str, &str)],
        ) -> Result<Vec<u8>, http::Error>,
    ) -> Result<Snapshot, Error> {
        let credential = session(self, credential).ok_or(Error::Unauthorized)?;
        let host = self.host(workspace).ok_or(Error::Invalid)?;
        let mut get = |route: &str, method: http::Method<'_>, headers: &[(&str, &str)]| {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Unavailable);
            }
            let result = request(host, route, method, headers)?;
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Unavailable);
            }
            Ok(result)
        };
        let (mut plan, mut name) = (None, None);
        let observed = Utc::now();
        let deadline = Instant::now() + Duration::from_secs(16);
        let empty = http::Method::PostJson(b"{}");
        let json =
            |bytes: &[u8]| serde_json::from_slice::<Value>(bytes).map_err(|_| Error::Invalid);
        let cookie = [
            ("Cookie", credential.header.as_str()),
            ("Accept", "application/json"),
        ];
        let rows = match self {
            Self::CommandCode => {
                let headers = [
                    cookie[0],
                    cookie[1],
                    ("Origin", "https://commandcode.ai"),
                    ("Referer", "https://commandcode.ai/"),
                ];
                let body = get(COMMAND_CODE_CREDITS, http::Method::Get, &headers)?;
                let mut rows = parsers::command_code(&json(&body)?)?;
                let lookup_budget = Duration::from_millis(4 * u64::from(COMMAND_CODE_PHASE_MS));
                let identity = if !rows.is_empty()
                    && deadline.saturating_duration_since(Instant::now()) >= lookup_budget
                {
                    get(COMMAND_CODE_SUBSCRIPTION, http::Method::Get, &headers)
                        .ok()
                        .and_then(|body| json(&body).ok())
                        .and_then(|body| {
                            plan = parsers::command_code_plan(&body, &mut rows);
                            command_code_identity(&body, credential.header.as_str())
                        })
                } else {
                    None
                };
                if cancel.load(Ordering::Relaxed) {
                    return Err(Error::Unavailable);
                }
                identify(rows, identity)
            }
            Self::Cursor => {
                let headers = [
                    cookie[0],
                    cookie[1],
                    ("Referer", "https://cursor.com/dashboard"),
                    ("Origin", "https://cursor.com"),
                ];
                let summary = get("/api/usage-summary", http::Method::Get, &headers[..3])?;
                let summary = json(&summary)?;
                // Only the summary is required, as in the desktop app.
                let mut more = |route: &str, method, headers: &[(&str, &str)]| {
                    if Instant::now() >= deadline {
                        return Ok(None);
                    }
                    match get(route, method, headers) {
                        // Without a pause the next request would go to a busy server.
                        Err(error @ (Error::Throttled | Error::ThrottledFor(_))) => Err(error),
                        result => Ok(result.ok().and_then(|body| json(&body).ok())),
                    }
                };
                let info = more("/api/dashboard/get-plan-info", empty, &headers)?;
                let sand = more("/api/dashboard/get-sand-usage-status", empty, &headers)?;
                let mut usage = parsers::Cursor {
                    summary,
                    info,
                    sand,
                    requests: None,
                    prepaid: None,
                };
                match usage.unified() {
                    Some(true) => {
                        let route = "/api/dashboard/get-user-prepaid-billing";
                        usage.prepaid = more(route, empty, &headers)?;
                    }
                    Some(false) => {
                        let user = more("/api/auth/me", http::Method::Get, &headers[..3])?;
                        if let Some(id) = user.as_ref().and_then(|user| user["sub"].as_str()) {
                            let id = utf8_percent_encode(id, NON_ALPHANUMERIC);
                            let route = format!("/api/usage?user={id}");
                            usage.requests = more(&route, http::Method::Get, &headers[..3])?;
                        }
                    }
                    None => (),
                }
                plan = usage.plan();
                usage.rows()?
            }
            Self::DeepSeek => {
                let headers = [
                    ("Authorization", credential.header.as_str()),
                    ("Accept", "application/json"),
                ];
                let ([start, end], tz) = month_so_far(Local::now().fixed_offset());
                let route = format!("{DEEPSEEK_COST_ROUTE}?start={start}&end={end}&tz={tz}");
                let body = get(&route, http::Method::Get, &headers)?;
                parsers::deepseek(&json(&body)?, [start, end])?
            }
            Self::Devin => {
                let organization = devin_organization(workspace).ok_or(Error::Invalid)?;
                let internal = organization.internal();
                let mut headers = vec![("Authorization", credential.header.as_str())];
                headers.extend(internal.map(|id| ("x-cog-org-id", id)));
                headers.push(("Accept", "application/json"));
                let mut last = Err(Error::Unavailable);
                for path in organization.quota_paths() {
                    if Instant::now() >= deadline {
                        return Err(Error::Timeout);
                    }
                    let route = format!("/api/{path}/billing/quota/usage");
                    last = get(&route, http::Method::Get, &headers).and_then(|body| json(&body));
                    // Only an address the site doesn't know is worth another one.
                    if !matches!(last, Err(Error::NotFound | Error::Invalid)) {
                        break;
                    }
                }
                let rows = parsers::devin(&last?, internal)?;
                for path in organization.plan_paths() {
                    if plan.is_some() || Instant::now() >= deadline {
                        break;
                    }
                    let route = format!("/api/{path}billing/subscription");
                    plan = match get(&route, http::Method::Get, &headers) {
                        Ok(body) => json(&body).ok().and_then(|body| parsers::devin_plan(&body)),
                        Err(Error::NotFound) => None,
                        Err(_) => break,
                    };
                }
                rows
            }
            Self::Gemini => {
                let [signature, variables] = [GEMINI_QUERY, GEMINI_VARIABLES]
                    .map(|value| utf8_percent_encode(value, NON_ALPHANUMERIC));
                let query = format!("query_signature={signature}&variables={variables}");
                let headers = [
                    cookie[0],
                    ("Accept", "*/*"),
                    ("Referer", "https://gemini.google.com/usage"),
                ];
                // Without a chosen account, the browser's own one and then the next few.
                let accounts = match google_account(workspace) {
                    Some(number) => vec![format!("/u/{number}")],
                    None => ["", "/u/1", "/u/2", "/u/3"].map(Into::into).into(),
                };
                let mut usage = None;
                for account in accounts {
                    if Instant::now() >= deadline {
                        return Err(Error::Timeout);
                    }
                    let route = format!("{account}{GEMINI_ROUTE}?{query}");
                    usage = parsers::gemini(&get(&route, http::Method::Get, &headers)?)?;
                    if usage.is_some() {
                        break;
                    }
                }
                let (rows, tier) = usage.ok_or(Error::Unauthorized)?;
                plan = tier;
                rows
            }
            Self::Grok => {
                let user_id = grok_user_id(workspace).ok_or(Error::Invalid)?;
                let headers = [
                    ("Authorization", credential.header.as_str()),
                    ("X-XAI-Token-Auth", "xai-grok-cli"),
                    ("x-userid", user_id),
                    ("Accept", "application/json"),
                ];
                let body = get("/v1/billing?format=credits", http::Method::Get, &headers)?;
                parsers::grok_credits(&json(&body)?, user_id)?
            }
            Self::OpenAi => {
                let headers = [
                    ("Authorization", credential.header.as_str()),
                    ("OpenAI-Organization", workspace.trim()),
                    ("Accept", "application/json"),
                ];
                let body = get(OPENAI_CREDITS, http::Method::Get, &headers)?;
                vec![parsers::openai_credits(&json(&body)?, observed)?]
            }
            Self::Qoder => {
                let (_, route) = qoder_target(workspace).ok_or(Error::Invalid)?;
                let origin = format!("https://{host}");
                let referer = format!("{origin}/account/usage");
                let headers = [
                    cookie[0],
                    cookie[1],
                    ("Origin", origin.as_str()),
                    ("Referer", referer.as_str()),
                    ("X-Requested-With", "XMLHttpRequest"),
                ];
                let body = get(route, http::Method::Get, &headers)?;
                let body = json(&body)?;
                let rows = parsers::qoder_credits(&body, route == QODER_TEAM_ROUTE)?;
                identify(rows, qoder_identity(&body, host))
            }
            Self::Hark => {
                let body = get("/api/billing/summary", http::Method::Get, &cookie)?;
                let body = json(&body)?;
                plan = parsers::hark_plan(&body);
                parsers::hark(&body)?
            }
            Self::Kimi => {
                let bearer = credential.header.as_str();
                let token = bearer.strip_prefix("Bearer ").ok_or(Error::Invalid)?;
                let cookie = secret(&["kimi-auth=", token]);
                let session = kimi_session(token);
                let mut headers = vec![
                    ("Authorization", bearer),
                    ("Cookie", cookie.as_str()),
                    ("Accept", "application/json"),
                    ("Origin", "https://www.kimi.com"),
                    ("Referer", "https://www.kimi.com/code/console"),
                    ("connect-protocol-version", "1"),
                    ("x-language", "en-US"),
                    ("x-msh-platform", "web"),
                ];
                headers.extend(session.iter().map(|(name, id)| (*name, id.as_str())));
                let coding = http::Method::PostJson(br#"{"scope":["FEATURE_CODING"]}"#);
                let usage = json(&get(KIMI_USAGE_ROUTE, coding, &headers)?)?;
                let stats = get(KIMI_PLAN_ROUTE, empty, &headers);
                let stats = stats.and_then(|body| json(&body)).unwrap_or_default();
                parsers::kimi(&usage, &stats)?
            }
            Self::Manus => {
                let headers = [
                    ("Authorization", credential.header.as_str()),
                    ("Accept", "application/json"),
                    ("Connect-Protocol-Version", "1"),
                ];
                let body = get("/user.v1.UserService/GetAvailableCredits", empty, &headers)?;
                parsers::manus(&json(&body)?)?
            }
            Self::MistralVibe => {
                let csrf = credential
                    .header
                    .split("; ")
                    .find_map(|pair| pair.strip_prefix("csrftoken="))
                    .ok_or(Error::Unauthorized)?;
                let headers = [cookie[0], cookie[1], ("X-CSRFTOKEN", csrf)];
                let body = get(VIBE_USAGE, http::Method::Get, &headers)?;
                parsers::mistral_vibe(&json(&body)?)?
            }
            Self::Trae => {
                let device = Some(workspace.trim()).filter(|device| !device.is_empty());
                let mut headers = vec![
                    ("Authorization", credential.header.as_str()),
                    ("Accept", "application/json"),
                    ("X-User-Region", "CN"),
                ];
                headers.extend(device.map(|device| ("X-Device-Id", device)));
                let body = get("/trae/api/v2/pay/ide_user_ent_usage", empty, &headers)?;
                parsers::trae(&json(&body)?)?
            }
            Self::TraeBrowser => {
                let headers = [
                    cookie[0],
                    cookie[1],
                    ("Origin", "https://www.trae.cn"),
                    ("Referer", "https://www.trae.cn/"),
                ];
                let exchange = Zeroizing::new(get(TRAE_TOKEN_ROUTE, empty, &headers)?);
                let mut exchange = json(&exchange)?;
                if exchange["code"] == 1001 {
                    return Err(Error::Unauthorized);
                }
                let token = exchange
                    .get_mut("Result")
                    .and_then(|result| result.get_mut("Token"))
                    .map(std::mem::take);
                let Some(Value::String(token)) = token else {
                    return Err(Error::Invalid);
                };
                let token = Zeroizing::new(token);
                if !super::valid_key(token.as_str()) {
                    return Err(Error::Invalid);
                }
                if Instant::now() >= deadline {
                    return Err(Error::Timeout);
                }
                let authorization = secret(&["Cloud-IDE-JWT ", token.as_str()]);
                let headers = [
                    headers[0],
                    headers[1],
                    headers[2],
                    headers[3],
                    ("Authorization", authorization.as_str()),
                ];
                let summary = get(
                    TRAE_SUMMARY_ROUTE,
                    http::Method::PostJson(br#"{"require_usage":true,"full_data":true}"#),
                    &headers,
                )?;
                parsers::trae_browser(&json(&summary)?)?
            }
            Self::StepFun => {
                let headers = stepfun_headers(&credential).ok_or(Error::Invalid)?;
                let body = get(
                    "/api/step.openapi.devcenter.Dashboard/QueryStepPlanRateLimit",
                    empty,
                    &headers,
                )?;
                parsers::stepfun(&json(&body)?)?
            }
            // Several of its requests run at once, in a module of their own.
            Self::Claude | Self::Muse => return Err(Error::Unavailable),
            Self::Notion => {
                let workspace = workspace_id(workspace).ok_or(Error::Invalid)?;
                let map = get("/api/v3/getSpaces", empty, &cookie)?;
                let (user, tier) = parsers::notion_workspace(&json(&map)?, workspace)?;
                if Instant::now() >= deadline {
                    return Err(Error::Timeout);
                }
                let payload =
                    serde_json::to_vec(&json!({"spaceId": workspace.hyphenated().to_string()}))
                        .map_err(|_| Error::Invalid)?;
                let result = get(
                    "/api/v3/getCreditRateLimitStatus",
                    http::Method::PostJson(&payload),
                    &cookie,
                )?;
                let rows = parsers::notion(&json(&result)?, observed)?;
                plan = tier;
                let scope = format!("{}{workspace}", user.hyphenated());
                identify(
                    rows,
                    Some(AccountIdentity::from_verified_parts(
                        AccountProvider::Notion,
                        &[&scope],
                    )),
                )
            }
            Self::OpenDesign => {
                let current = get("/api/v1/workspaces/current", http::Method::Get, &cookie)?;
                let workspace = json(&current)?;
                let id = workspace["workspaceId"]
                    .as_str()
                    .filter(|id| valid_id(id))
                    .ok_or(Error::Invalid)?;
                if Instant::now() >= deadline {
                    return Err(Error::Timeout);
                }
                let mut headers = cookie.to_vec();
                headers.push(("X-Vela-Workspace-Id", id));
                let result = get(
                    &format!("/api/v1/workspaces/{id}/billing/coding-plan-usage"),
                    http::Method::Get,
                    &headers,
                )?;
                let usage = json(&result)?;
                let rows = parsers::opendesign(&usage, id)?;
                let mut tiers = [&usage["tier"], &workspace["personalMembershipTier"]].into_iter();
                name = person(&workspace["workspaceName"]);
                plan = tiers.find_map(|tier| plan_name(tier.as_str()?));
                identify(
                    rows,
                    Some(AccountIdentity::from_verified_parts(
                        AccountProvider::OpenDesign,
                        &[id],
                    )),
                )
            }
            Self::MimoConsole => {
                let headers = [
                    cookie[0],
                    cookie[1],
                    ("Origin", "https://mimo.mi.com"),
                    ("Referer", "https://mimo.mi.com/platform/console/balance"),
                ];
                let mut read = |route| {
                    let body = get(route, http::Method::Get, &headers).map_err(|error| {
                        // An ended session is sent to the sign-in page.
                        let ended = matches!(error, Error::Forbidden | Error::Redirected);
                        if ended { Error::Unauthorized } else { error }
                    })?;
                    parsers::mimo_body(json(&body)?)
                };
                let balance = read("/platform/api/v1/balance")?;
                let mut more = |route| {
                    let left = Instant::now() < deadline;
                    left.then(|| read(route).ok()).flatten().unwrap_or_default()
                };
                let detail = more("/platform/api/v1/tokenPlan/detail");
                let usage = more("/platform/api/v1/tokenPlan/usage");
                let spend = more("/platform/api/v1/usage");
                let (rows, tier) =
                    parsers::mimo_console(&balance, &detail, &usage, &spend, observed)?;
                plan = Some(tier);
                rows
            }
            Self::OpenCodeConsole => {
                let workspace = match opencode_workspace(workspace) {
                    Some(id) => id.to_owned(),
                    None => {
                        let body = get("/console/api/orgs", http::Method::Get, &cookie)?;
                        let rows = json(&body)?;
                        let ids = rows.as_array().into_iter().flatten();
                        ids.filter_map(|row| opencode_workspace(row["id"].as_str()?))
                            .next()
                            .ok_or(Error::Invalid)?
                            .to_owned()
                    }
                };
                let headers = [cookie[0], cookie[1], ("x-org-id", workspace.as_str())];
                let mut read = |route| get(route, http::Method::Get, &headers);
                let go = read("/console/api/go/status")?;
                let mut rows = parsers::opencode_go(&json(&go)?)?;
                plan = (!rows.is_empty()).then(|| "Go".into());
                let billing = read("/console/api/billing/status");
                match billing.and_then(|body| parsers::opencode_balance(&json(&body)?)) {
                    Ok(balance) => rows.extend(balance),
                    // The windows stand without the balance.
                    Err(_) if !rows.is_empty() => (),
                    Err(error) => return Err(error),
                }
                rows
            }
            Self::Ollama => {
                let body = get(
                    "/settings",
                    http::Method::Get,
                    &[
                        ("Cookie", credential.header.as_str()),
                        ("Accept", "text/html"),
                    ],
                )?;
                let page = std::str::from_utf8(&body).map_err(|_| Error::Invalid)?;
                plan = parsers::ollama_plan(page);
                name = parsers::ollama_name(page);
                parsers::ollama(page)?
            }
            Self::WorkBuddyCn | Self::WorkBuddyInternational => {
                let international = self == Self::WorkBuddyInternational;
                plan = Some("Personal".into());
                let mut headers = vec![
                    ("Authorization", credential.header.as_str()),
                    ("Accept", "application/json"),
                ];
                // The international site has the shorter address, and the older one too.
                let mut post = |route: &str, body: &[u8], headers: &[(&str, &str)]| {
                    let short = route.strip_prefix("/v2").filter(|_| international);
                    let method = http::Method::PostJson(body);
                    match get(short.unwrap_or(route), method, headers) {
                        Err(Error::NotFound) if short.is_some() => get(route, method, headers),
                        result => result,
                    }
                };
                if let Some((enterprise, user)) = workbuddy_enterprise(workspace) {
                    headers.extend([
                        ("X-User-Id", user),
                        ("X-Enterprise-Id", enterprise),
                        ("X-Tenant-Id", enterprise),
                    ]);
                    plan = Some("Enterprise".into());
                    let route = "/v2/billing/meter/get-enterprise-user-usage";
                    let body = post(route, b"{}", &headers)?;
                    let rows = parsers::workbuddy_enterprise(&json(&body)?)?;
                    let realm = if international { "ai:" } else { "" };
                    let id = format!("{realm}enterprise:{enterprise}:{user}");
                    let account =
                        AccountIdentity::from_verified_parts(AccountProvider::WorkBuddy, &[&id]);
                    identify(rows, Some(account))
                } else {
                    let end = observed
                        .checked_add_days(Days::new(101 * 365))
                        .ok_or(Error::Invalid)?;
                    let format = |time: chrono::DateTime<Utc>| {
                        time.with_timezone(&Local)
                            .format("%Y-%m-%d %H:%M:%S")
                            .to_string()
                    };
                    let payload = serde_json::to_vec(&json!({
                        "PageNumber": 1,
                        "PageSize": WORKBUDDY_PAGE_SIZE,
                        "ProductCode": "p_tcaca",
                        "Status": [0, 3],
                        "PackageEndTimeRangeBegin": format(observed),
                        "PackageEndTimeRangeEnd": format(end),
                    }))
                    .map_err(|_| Error::Invalid)?;
                    let body = post("/v2/billing/meter/get-user-resource", &payload, &headers)?;
                    parsers::workbuddy(&json(&body)?, WORKBUDDY_PAGE_SIZE, international, observed)?
                }
            }
            Self::Zed => {
                let body = get("/frontend/billing/usage", http::Method::Get, &cookie)?;
                let body = json(&body)?;
                plan = parsers::zed_plan(&body);
                parsers::zed(&body)?
            }
        };
        if rows.is_empty() {
            return Err(Error::Unavailable);
        }
        Ok(Snapshot {
            rows,
            observed,
            spending_enabled: None,
            plan,
            notices: Vec::new(),
            accounts: Vec::new(),
            name,
        })
    }
}

/// The first second of the month and the end of today, with the offset DeepSeek counts days in.
/// It has one offset for the whole month, also when the clocks changed in it.
fn month_so_far(now: DateTime<FixedOffset>) -> ([i64; 2], i32) {
    let midnight = |date: chrono::NaiveDate| {
        let midnight = date.and_hms_opt(0, 0, 0).expect("a time of day");
        now.offset()
            .from_local_datetime(&midnight)
            .unwrap()
            .timestamp()
    };
    let today = now.date_naive();
    let first = today.with_day(1).expect("a first day");
    let day = 24 * 60 * 60;
    let tz = now.offset().local_minus_utc();
    ([midnight(first), midnight(today) + day], tz)
}

/// What the Kimi console sends about the session beside its token, which names all of it.
fn kimi_session(token: &str) -> Vec<(&'static str, String)> {
    let payload = token.split('.').nth(1).filter(|_| jwt(token));
    let payload = payload.and_then(|payload| URL_SAFE_NO_PAD.decode(payload).ok());
    let payload = payload.and_then(|payload| serde_json::from_slice::<Value>(&payload).ok());
    let payload = payload.unwrap_or_default();
    let names = [
        ("x-msh-device-id", "device_id"),
        ("x-msh-session-id", "ssid"),
        ("x-traffic-id", "sub"),
    ];
    let named = |(header, name)| Some((header, verified_provider_id(&payload[name])?));
    names.into_iter().filter_map(named).collect()
}

fn workspace_id(input: &str) -> Option<Uuid> {
    let input = input.trim();
    matches!(input.len(), 32 | 36)
        .then(|| Uuid::parse_str(input).ok())
        .flatten()
}

/// A Devin organization by its internal ID (`org-…`) or by the name in its address.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Organization<'a> {
    Internal(&'a str),
    Named(&'a str),
}

fn devin_organization(input: &str) -> Option<Organization<'_>> {
    let input = input.trim();
    // The address of any page of the organization names it too.
    let path = match input.strip_prefix("https://") {
        Some(address) => {
            let (host, path) = address.split_once('/')?;
            if host != "devin.ai" && !host.ends_with(".devin.ai") {
                return None;
            }
            let path = path.split(['?', '#']).next()?;
            if !path.starts_with("org/") && !path.starts_with("organizations/") {
                return None;
            }
            path
        }
        None => input,
    };
    let mut parts = path.trim_matches('/').split('/');
    let first = parts.next()?;
    let id = match first {
        "org" | "organizations" => parts.next()?,
        _ => first,
    };
    if !valid_id(id) || (!input.starts_with("https://") && parts.next().is_some()) {
        return None;
    }
    let internal = id
        .strip_prefix("org_")
        .or_else(|| id.strip_prefix("org-"))
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric()));
    if internal {
        Some(Organization::Internal(id))
    } else {
        (!matches!(id, "org_" | "org-")).then_some(Organization::Named(id))
    }
}

impl<'a> Organization<'a> {
    fn internal(self) -> Option<&'a str> {
        match self {
            Self::Internal(id) => Some(id),
            Self::Named(_) => None,
        }
    }

    fn quota_paths(self) -> [String; 2] {
        match self {
            Self::Internal(id) => [id.into(), format!("organizations/{id}")],
            Self::Named(name) => [format!("org/{name}"), name.into()],
        }
    }

    /// The first path has no organization, because the header names it.
    fn plan_paths(self) -> Vec<String> {
        match self {
            Self::Internal(id) => vec![
                String::new(),
                format!("organizations/{id}/"),
                format!("{id}/"),
            ],
            Self::Named(name) => vec![format!("org/{name}/"), format!("{name}/")],
        }
    }
}

fn opencode_workspace(input: &str) -> Option<&str> {
    let input = input.trim();
    let id = match input.strip_prefix("https://opencode.ai/") {
        Some(path) => {
            let mut parts = path.split(['/', '?', '#']);
            matches!(parts.next()?, "workspace" | "console").then_some(())?;
            parts.next()?
        }
        None => input,
    };
    let rest = id
        .strip_prefix("wrk_")
        .or_else(|| id.strip_prefix("org_"))?;
    (!rest.is_empty() && valid_id(id)).then_some(id)
}

fn workbuddy_enterprise(input: &str) -> Option<(&str, &str)> {
    let (enterprise, user) = input.trim().split_once('/')?;
    (valid_id(enterprise) && valid_id(user)).then_some((enterprise, user))
}

/// The N of `/u/N`, which chooses one of the Google accounts in a session.
fn google_account(input: &str) -> Option<&str> {
    let input = input.trim();
    let number = input.trim_start_matches('/').strip_prefix("u/");
    let number = number.unwrap_or(input);
    matches!(number.as_bytes(), [b'0'..=b'9']).then_some(number)
}

fn grok_user_id(input: &str) -> Option<&str> {
    let input = input.trim();
    (!input.is_empty()
        && input.len() <= 128
        && !input.eq_ignore_ascii_case("unknown")
        && input
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:|".contains(&byte)))
    .then_some(input)
}

fn command_code_identity(body: &Value, cookie: &str) -> Option<AccountIdentity> {
    let data = body.get("data")?.as_object()?;
    if body.get("success")?.as_bool() != Some(true) {
        return None;
    }
    verified_provider_id(
        data.get("planId")
            .filter(|value| !value.is_null())
            .or_else(|| data.get("plan_id"))?,
    )?;
    let candidates = [
        data.get("userId"),
        data.get("user_id"),
        data.get("metadata")
            .and_then(|metadata| metadata.get("commandCodeUserId")),
    ];
    let mut values = candidates
        .into_iter()
        .flatten()
        .filter(|value| !value.is_null());
    let id = verified_provider_id(values.next()?)?;
    if cookie_pairs(cookie)?
        .iter()
        .any(|(_, value)| *value == id.as_str())
        || values.any(|value| verified_provider_id(value).as_deref() != Some(id.as_str()))
    {
        return None;
    }
    Some(AccountIdentity::from_verified_parts(
        AccountProvider::CommandCode,
        &[&id],
    ))
}

fn qoder_identity(body: &Value, host: &str) -> Option<AccountIdentity> {
    let site = match host {
        "qoder.com" => "global",
        "qoder.com.cn" => "cn",
        _ => return None,
    };
    let payload = body
        .get("data")
        .filter(|value| value.is_object())
        .unwrap_or(body);
    let camel = payload.get("userId").filter(|value| !value.is_null());
    let snake = payload.get("user_id").filter(|value| !value.is_null());
    let id = verified_provider_id(camel.or(snake)?)?;
    if let Some(other) = snake.filter(|_| camel.is_some())
        && verified_provider_id(other).as_deref() != Some(id.as_str())
    {
        return None;
    }
    Some(AccountIdentity::from_verified_parts(
        AccountProvider::Qoder,
        &[site, &format!("user:{id}")],
    ))
}

fn qoder_target(input: &str) -> Option<(&'static str, &'static str)> {
    let (host, path) = input.trim().strip_prefix("https://")?.split_once('/')?;
    let host = match host {
        "qoder.com" => "qoder.com",
        "qoder.com.cn" => "qoder.com.cn",
        _ => return None,
    };
    let route = if QODER_CREDITS_ROUTE.strip_prefix('/') == Some(path) {
        QODER_CREDITS_ROUTE
    } else if QODER_TEAM_ROUTE.strip_prefix('/') == Some(path) {
        QODER_TEAM_ROUTE
    } else {
        return None;
    };
    Some((host, route))
}

pub(super) fn verified_provider_id(value: &Value) -> Option<String> {
    if let Some(id) = value.as_str() {
        let id = id.trim();
        (valid_id(id) && !id.eq_ignore_ascii_case("unknown")).then(|| id.to_owned())
    } else {
        value
            .as_u64()
            .filter(|&id| (1..=9_007_199_254_740_991).contains(&id))
            .map(|id| id.to_string())
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn cookie_value(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| matches!(b, 0x21 | 0x23..=0x2b | 0x2d..=0x3a | 0x3c..=0x5b | 0x5d..=0x7e))
}

impl Provider {
    /// The others send the session cookies they know by name and leave out the rest.
    pub(super) fn sends_every_cookie(self) -> bool {
        matches!(
            self,
            Self::Gemini | Self::Muse | Self::OpenDesign | Self::Qoder | Self::TraeBrowser
        )
    }
}

/// What a pasted Cookie lacks. The MiMo console moved, and one from its old address has a
/// session cookie of another name.
pub(super) fn missing_cookies(source: Provider, raw: &str) -> Option<String> {
    if source != Provider::MimoConsole || raw.trim().is_empty() {
        return None;
    }
    let pairs = cookie_pairs(raw).unwrap_or_default();
    let has = |name| {
        pairs
            .iter()
            .any(|(key, value)| *key == name && !value.is_empty())
    };
    let mut missing = vec![MIMO_SESSION, "userId"];
    missing.retain(|name| !has(*name));
    (!missing.is_empty()).then(|| missing.join(", "))
}

fn cookie_pairs(raw: &str) -> Option<Vec<(&str, &str)>> {
    let input = raw.trim();
    let input = input
        .split_once(':')
        .filter(|(prefix, _)| prefix.eq_ignore_ascii_case("cookie"))
        .map_or(input, |(_, value)| value.trim());
    let mut pairs = Vec::new();
    let mut names = BTreeSet::new();
    for piece in input.split(';') {
        let (name, value) = piece.trim().split_once('=')?;
        if pairs.len() == 64
            || name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+.^_\x60|~-".contains(&b))
            || (!value.is_empty() && !cookie_value(value))
            || !names.insert(name)
        {
            return None;
        }
        pairs.push((name, value));
    }
    Some(pairs)
}

fn named_cookie<'a>(raw: &'a str, name: &str) -> Option<&'a str> {
    if let Some(pairs) = cookie_pairs(raw)
        && let Some((_, value)) = pairs
            .into_iter()
            .find(|(key, value)| *key == name && !value.is_empty())
    {
        return Some(value);
    }
    if raw.split_once('=').is_some_and(|(key, _)| key == name) {
        return None;
    }
    // A bare session credential may include base64 padding.
    let bare = raw.trim().trim_end_matches('=');
    (!bare.contains('=') && cookie_value(raw)).then_some(raw)
}

fn jwt(raw: &str) -> bool {
    let mut parts = raw.split('.');
    (0..3).all(|_| {
        parts.next().is_some_and(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
    }) && parts.next().is_none()
}

fn hark_token(raw: &str) -> Option<&str> {
    let token = named_cookie(raw, "__Secure-hark.session_token")?;
    let mut canonical = Zeroizing::new(Vec::with_capacity(token.len()));
    canonical.extend(percent_encoding::percent_decode_str(token));
    let canonical = std::str::from_utf8(&canonical).ok()?;
    let (session, signature) = canonical.split_once('.')?;
    let trimmed_signature = signature.trim_end_matches('=');
    ((16..=128).contains(&session.len())
        && session.bytes().all(|byte| byte.is_ascii_alphanumeric())
        && (16..=256).contains(&trimmed_signature.len())
        && signature.len() - trimmed_signature.len() <= 2
        && trimmed_signature
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"+/_-".contains(&byte)))
    .then_some(token)
}

/// The token of an Authorization header, or the text as it is.
fn bearer(raw: &str) -> &str {
    let token = raw
        .split_once(':')
        .filter(|(label, _)| label.eq_ignore_ascii_case("authorization"))
        .map_or(raw, |(_, value)| value.trim());
    token
        .split_once(' ')
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map_or(token, |(_, value)| value.trim())
}

struct Session {
    header: Zeroizing<String>,
    device: Option<String>,
}

fn stepfun_headers(session: &Session) -> Option<[(&str, &str); 6]> {
    Some([
        ("Cookie", session.header.as_str()),
        ("Accept", "application/json"),
        ("oasis-appid", "10300"),
        ("oasis-platform", "web"),
        ("oasis-webid", session.device.as_deref()?),
        ("Origin", "https://platform.stepfun.com"),
    ])
}

/// StepFun's session is an access token for half an hour and one that renews it for about 30
/// days, joined by three dots. Returns the cookies with the next session.
pub(super) fn renew_stepfun(
    raw: &str,
    post: impl FnOnce(&str, &str, http::Method<'_>, &[(&str, &str)]) -> Result<Vec<u8>, http::Error>,
) -> Result<String, Error> {
    #[derive(Default, serde::Deserialize)]
    #[serde(default)]
    struct Raw {
        raw: Token,
    }
    #[derive(Default, serde::Deserialize)]
    #[serde(default, rename_all = "camelCase")]
    struct Answer {
        access_token: Raw,
        refresh_token: Raw,
    }
    const ROUTE: &str = "/passport/proto.api.passport.v1.PassportService/RefreshToken";
    let before = session(Provider::StepFun, raw).ok_or(Error::Unauthorized)?;
    let headers = stepfun_headers(&before).ok_or(Error::Invalid)?;
    let host = "platform.stepfun.com";
    let answer = post(host, ROUTE, http::Method::PostJson(b"{}"), &headers)?;
    let answer = Zeroizing::new(answer);
    let answer: Answer = serde_json::from_slice(&answer).map_err(|_| Error::Invalid)?;
    let (access, next) = (&answer.access_token.raw.0, &answer.refresh_token.raw.0);
    let known = named_cookie(&before.header, "Oasis-Token").and_then(|old| old.split_once("..."));
    let refresh = match next.as_str() {
        "" => known.map_or("", |(_, refresh)| refresh),
        next => next,
    };
    let token = secret(&[access, "...", refresh]);
    let device = before.device.as_deref().unwrap_or_default();
    let cookies = cookie_header([("Oasis-Token", token.as_str()), ("Oasis-Webid", device)]);
    let cookies = cookies
        .filter(|cookies| !access.is_empty() && session(Provider::StepFun, cookies).is_some());
    Ok(cookies.ok_or(Error::Unavailable)?.to_string())
}

/// The value of the session cookie that a pasted Cursor sign-in holds.
pub(super) fn cursor_token(raw: &str) -> Option<Zeroizing<String>> {
    let session = session(Provider::Cursor, raw)?;
    let (_, value) = session.header.split_once('=')?;
    Some(secret(&[value]))
}

/// Text with a secret in it, written once into the only copy.
fn secret(parts: &[&str]) -> Zeroizing<String> {
    Zeroizing::new(parts.concat())
}

fn cookie_header<'a>(
    pairs: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Option<Zeroizing<String>> {
    let pairs = pairs.into_iter();
    let parts: Vec<_> = pairs
        .flat_map(|(name, value)| ["; ", name, "=", value])
        .collect();
    parts.get(1..).map(secret)
}

fn session(source: Provider, raw: &str) -> Option<Session> {
    if raw.bytes().any(|b| b.is_ascii_control()) {
        return None;
    }
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 8192 {
        return None;
    }
    let mut device = None;
    let header = match source {
        Provider::CommandCode | Provider::MistralVibe | Provider::Zed => {
            dashboard_cookie(source, raw)?
        }
        Provider::Claude => secret(&["sessionKey=", claude::session_key(raw)?]),
        Provider::Cursor => {
            let pairs = cookie_pairs(raw)?;
            let [("WorkosCursorSessionToken", value)] = pairs.as_slice() else {
                return None;
            };
            if value.is_empty() {
                return None;
            }
            secret(&["WorkosCursorSessionToken=", value])
        }
        Provider::DeepSeek | Provider::OpenAi => {
            let token = bearer(raw);
            // A key for the API doesn't open the platform.
            (super::valid_key(token) && !token.starts_with("sk-"))
                .then(|| secret(&["Bearer ", token]))?
        }
        Provider::Kimi => {
            let token = bearer(raw);
            let named = |name| named_cookie(token, name);
            let token = named("kimi-auth").or_else(|| named("access_token"))?;
            super::valid_key(token).then(|| secret(&["Bearer ", token]))?
        }
        Provider::Devin | Provider::Grok => {
            let token = bearer(raw);
            let unpadded = token.trim_end_matches('=');
            (super::valid_key(token)
                && !unpadded.is_empty()
                && !unpadded.contains('=')
                && match source {
                    Provider::Devin => !token.starts_with("cog_") && !token.starts_with("apk_"),
                    Provider::Grok => !token.starts_with("xai-"),
                    _ => unreachable!(),
                })
            .then(|| secret(&["Bearer ", token]))?
        }
        Provider::Gemini => {
            let pairs = cookie_pairs(raw)?;
            let names = ["SID", "__Secure-1PSID", "__Secure-3PSID"];
            let mut known = pairs.iter();
            known.find(|(name, value)| names.contains(name) && !value.is_empty())?;
            cookie_header(pairs)?
        }
        Provider::MimoConsole => {
            let pairs = cookie_pairs(raw)?;
            let find = |name| {
                let mut pairs = pairs.iter();
                pairs.find(|(key, value)| *key == name && !value.is_empty())
            };
            find(MIMO_SESSION)?;
            find("userId")?;
            let names = ["mimo-mi-st_ph", MIMO_SESSION, "mimo-mi-st_slh", "userId"];
            cookie_header(names.into_iter().filter_map(find).copied())?
        }
        Provider::OpenCodeConsole => {
            let name = "__Host-console_session";
            secret(&[name, "=", named_cookie(raw, name)?])
        }
        Provider::Hark => secret(&["__Secure-hark.session_token=", hark_token(raw)?]),
        Provider::Manus => {
            let raw = named_cookie(raw, "session_id")?;
            jwt(raw).then(|| secret(&["Bearer ", raw]))?
        }
        Provider::Notion => secret(&["token_v2=", named_cookie(raw, "token_v2")?]),
        Provider::Muse | Provider::Qoder | Provider::TraeBrowser => {
            let pairs = cookie_pairs(raw)?;
            if !pairs.iter().any(|(_, value)| !value.is_empty())
                || pairs.iter().any(|(name, _)| {
                    [
                        "Domain",
                        "Path",
                        "Expires",
                        "Max-Age",
                        "SameSite",
                        "Secure",
                        "HttpOnly",
                        "Partitioned",
                        "Priority",
                    ]
                    .iter()
                    .any(|attribute| name.eq_ignore_ascii_case(attribute))
                })
            {
                return None;
            }
            cookie_header(pairs)?
        }
        Provider::Ollama | Provider::OpenDesign => {
            let pairs = cookie_pairs(raw)?;
            cookie_header(pairs.into_iter().filter(|(name, value)| {
                source == Provider::OpenDesign || (!value.is_empty() && ollama_cookie_name(name))
            }))?
        }
        Provider::StepFun => {
            let pairs = cookie_pairs(raw)?;
            let get = |name| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| *value)
            };
            let token = get("Oasis-Token").filter(|token| !token.is_empty())?;
            let webid = get("Oasis-Webid").filter(|id| valid_id(id))?;
            device = Some(webid.into());
            cookie_header([("Oasis-Token", token), ("Oasis-Webid", webid)])?
        }
        Provider::Trae => jwt(raw).then(|| secret(&["Cloud-IDE-JWT ", raw]))?,
        Provider::WorkBuddyCn | Provider::WorkBuddyInternational => {
            let unpadded = raw.trim_end_matches('=');
            (super::valid_key(raw) && !unpadded.is_empty() && !unpadded.contains('='))
                .then(|| secret(&["Bearer ", raw]))?
        }
    };
    Some(Session { header, device })
}

fn dashboard_cookie(source: Provider, raw: &str) -> Option<Zeroizing<String>> {
    let mut has_session = false;
    let mut has_csrf = false;
    let mut cookies = Vec::new();
    for (name, value) in cookie_pairs(raw)? {
        if value.is_empty() {
            continue;
        }
        let (session, extra) = match source {
            Provider::CommandCode => match name.to_ascii_lowercase().as_str() {
                "__secure-commandcode_prod_.session_token"
                | "__host-commandcode_prod_.session_token"
                | "commandcode_prod_.session_token" => (true, false),
                "__secure-commandcode_prod_.session_data"
                | "__host-commandcode_prod_.session_data"
                | "commandcode_prod_.session_data" => (false, true),
                _ => (false, false),
            },
            Provider::Zed => (
                name == "zed.session",
                matches!(name, "c15t" | "__cf_bm" | "cf_clearance"),
            ),
            Provider::MistralVibe => {
                has_csrf |= name == "csrftoken";
                (
                    name.strip_prefix("ory_session_")
                        .is_some_and(|suffix| !suffix.is_empty()),
                    name == "csrftoken",
                )
            }
            _ => return None,
        };
        has_session |= session;
        if session || extra {
            cookies.push((name, value));
        }
    }
    (has_session && (source != Provider::MistralVibe || has_csrf))
        .then(|| cookie_header(cookies))
        .flatten()
}

fn ollama_cookie_name(name: &str) -> bool {
    matches!(
        name,
        "session"
            | "__Secure-session"
            | "ollama_session"
            | "__Host-ollama_session"
            | "wos-session"
            | "__Secure-next-auth.session-token"
            | "next-auth.session-token"
    ) || [
        "next-auth.session-token.",
        "__Secure-next-auth.session-token.",
    ]
    .iter()
    .any(|prefix| {
        name.strip_prefix(prefix).is_some_and(|index| {
            !index.is_empty() && index.len() <= 3 && index.bytes().all(|b| b.is_ascii_digit())
        })
    })
}
