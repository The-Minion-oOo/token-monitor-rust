mod parsers;
#[cfg(test)]
mod tests;

use chrono::Utc;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use uuid::Uuid;

use super::{Error, http, readings::Snapshot};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Provider {
    Hark,
    Manus,
    Notion,
    Ollama,
    OpenDesign,
    StepFun,
    Trae,
}

impl Provider {
    pub fn host(self) -> &'static str {
        match self {
            Self::Hark => "hark.com",
            Self::Manus => "api.manus.im",
            Self::Notion => "app.notion.com",
            Self::Ollama => "ollama.com",
            Self::OpenDesign => "amr-api.open-design.ai",
            Self::StepFun => "platform.stepfun.com",
            Self::Trae => "api.trae.cn",
        }
    }

    pub fn input_label(self) -> &'static str {
        match self {
            Self::Hark => "Hark session token",
            Self::Manus => "Manus session ID",
            Self::Notion => "Notion token_v2",
            Self::Ollama => "Ollama session Cookie",
            Self::OpenDesign => "OpenDesign API Cookie",
            Self::StepFun => "StepFun Oasis-Token and Oasis-Webid Cookie",
            Self::Trae => "Trae CN access token",
        }
    }

    pub fn needs_workspace(self) -> bool {
        self == Self::Notion
    }

    pub fn configured(self, credential: &str, workspace: &str) -> bool {
        (!self.needs_workspace() || workspace_id(workspace).is_some())
            && session(self, credential).is_some()
    }

    pub fn check(
        self,
        credential: &str,
        workspace: &str,
        cancel: &AtomicBool,
    ) -> Result<Snapshot, Error> {
        self.check_with(
            credential,
            workspace,
            cancel,
            |host, route, method, headers| {
                http::request(host, 443, route, method, headers, 512 * 1024)
            },
        )
    }

    fn check_with(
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
        let mut get = |route: &str, method, headers: &[(&str, &str)]| {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Unavailable);
            }
            let result = request(self.host(), route, method, headers)?;
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Unavailable);
            }
            Ok(result)
        };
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
            Self::Hark => {
                let body = get("/api/billing/summary", http::Method::Get, &cookie)?;
                parsers::hark(&json(&body)?)?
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
            Self::Trae => {
                let headers = [
                    ("Authorization", credential.header.as_str()),
                    ("Accept", "application/json"),
                    ("X-User-Region", "CN"),
                ];
                let body = get("/trae/api/v2/pay/ide_user_ent_usage", empty, &headers)?;
                parsers::trae(&json(&body)?)?
            }
            Self::StepFun => {
                let device = credential.device.as_deref().ok_or(Error::Invalid)?;
                let headers = [
                    ("Cookie", credential.header.as_str()),
                    ("Accept", "application/json"),
                    ("oasis-appid", "10300"),
                    ("oasis-platform", "web"),
                    ("oasis-webid", device),
                    ("Origin", "https://platform.stepfun.com"),
                ];
                let body = get(
                    "/api/step.openapi.devcenter.Dashboard/QueryStepPlanRateLimit",
                    empty,
                    &headers,
                )?;
                parsers::stepfun(&json(&body)?)?
            }
            Self::Notion => {
                let workspace = workspace_id(workspace).ok_or(Error::Invalid)?;
                let map = get("/api/v3/getSpaces", empty, &cookie)?;
                parsers::notion_workspace(&json(&map)?, workspace)?;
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
                parsers::notion(&json(&result)?, observed)?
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
                parsers::opendesign(&json(&result)?, id)?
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
                parsers::ollama(std::str::from_utf8(&body).map_err(|_| Error::Invalid)?)?
            }
        };
        if rows.is_empty() {
            return Err(Error::Unavailable);
        }
        Ok(Snapshot {
            rows,
            observed,
            spending_enabled: None,
            notices: Vec::new(),
        })
    }
}

fn workspace_id(input: &str) -> Option<Uuid> {
    let input = input.trim();
    matches!(input.len(), 32 | 36)
        .then(|| Uuid::parse_str(input).ok())
        .flatten()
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
    let canonical = percent_encoding::percent_decode_str(token)
        .decode_utf8()
        .ok()?;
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

struct Session {
    header: String,
    device: Option<String>,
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
        Provider::Hark => format!("__Secure-hark.session_token={}", hark_token(raw)?),
        Provider::Manus => {
            let raw = named_cookie(raw, "session_id")?;
            jwt(raw).then(|| format!("Bearer {raw}"))?
        }
        Provider::Notion => format!("token_v2={}", named_cookie(raw, "token_v2")?),
        Provider::Ollama | Provider::OpenDesign => {
            let pairs = cookie_pairs(raw)?;
            let cookies: Vec<_> = pairs
                .iter()
                .filter(|(name, value)| {
                    source == Provider::OpenDesign
                        || (!value.is_empty() && ollama_cookie_name(name))
                })
                .map(|(name, value)| format!("{name}={value}"))
                .collect();
            if cookies.is_empty() {
                return None;
            }
            cookies.join("; ")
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
            format!("Oasis-Token={token}; Oasis-Webid={webid}")
        }
        Provider::Trae => jwt(raw).then(|| format!("Cloud-IDE-JWT {raw}"))?,
    };
    Some(Session { header, device })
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
