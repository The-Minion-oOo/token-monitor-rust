//! Sign-ins and API keys that are already on this computer, for a provider the user
//! turned on without saving a credential. Files are only read. An app that renews its
//! own token does so itself, and an expired or sealed one is left alone.

use super::{Credential, Error, MAX_KEY_LENGTH, Source, Team, valid_id, web};
use crate::desktop_import::read_local_file;
use crate::platform::{
    HOME_VARIABLE, LOCAL_FOLDER, LOCAL_VARIABLE, ROAMING_FOLDER, ROAMING_VARIABLE, local_directory,
};
use crate::transcripts::{editor_state, opencode_credentials};
use crate::windows::hub_receiver::{AccountIdentity, AccountProvider};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::Utc;
use serde_json::Value;
use std::path::{Path, PathBuf};
use zeroize::{Zeroize, Zeroizing};

mod hermes;
mod minimax_code;

const FILE_LIMIT: u64 = 1024 * 1024;
const OPENCODE: &str = "https://opencode.ai";

/// The variables the desktop app reads, in its order.
fn variables(source: Source) -> &'static [&'static str] {
    match source {
        Source::OpenCode => &["TOKEN_MONITOR_OPENCODE_API_KEY"],
        Source::Cline => &["CLINE_API_KEY", "CLINEPASS_API_KEY"],
        Source::Factory => &["FACTORY_API_KEY"],
        Source::Kimi => &["KIMI_CODE_API_KEY"],
        Source::DeepSeek => &["DEEPSEEK_API_KEY", "DEEPSEEK_KEY"],
        Source::MiniMax | Source::MiniMaxCn => &["MINIMAX_CODING_API_KEY"],
        Source::OpenRouterKey => &["TOKEN_MONITOR_OPENROUTER_API_KEY", "OPENROUTER_API_KEY"],
        Source::Vercel => &[
            "TOKEN_MONITOR_VERCEL_API_KEY",
            "VERCEL_AI_GATEWAY_API_KEY",
            "AI_GATEWAY_API_KEY",
        ],
        Source::Ollama => &["TOKEN_MONITOR_OLLAMA_API_KEY", "OLLAMA_API_KEY"],
        Source::ZaiGlobal | Source::ZaiChina => &[
            "ZAI_API_KEY",
            "Z_AI_API_KEY",
            "GLM_API_KEY",
            "ZHIPU_API_KEY",
        ],
        Source::ZaiTeam => &["ZAI_TEAM_API_KEY", "BIGMODEL_TEAM_API_KEY"],
        Source::Copilot => &["COPILOT_API_TOKEN", "GITHUB_COPILOT_TOKEN"],
        _ => &[],
    }
}

pub(super) fn reads(source: Source) -> bool {
    use web::Provider::{Cursor, WorkBuddyCn, WorkBuddyInternational};
    !variables(source).is_empty()
        || matches!(
            source,
            Source::Hermes
                | Source::MiniMaxCode(_)
                | Source::Web(Cursor | WorkBuddyCn | WorkBuddyInternational)
        )
}

pub(super) fn read(source: Source) -> Result<Credential, Error> {
    read_with(source, &|name| std::env::var(name).ok())
}

type Environment<'a> = dyn Fn(&str) -> Option<String> + 'a;

fn setting(environment: &Environment, name: &str) -> Option<String> {
    let value = Zeroizing::new(environment(name)?);
    let value = clean(&value);
    (!value.is_empty()).then(|| value.to_owned())
}

/// The account that `grok usage` reports on.
pub(super) fn grok_account() -> Result<AccountIdentity, Error> {
    grok_account_with(&|name| std::env::var(name).ok())
}

fn grok_account_with(environment: &Environment) -> Result<AccountIdentity, Error> {
    let home = match setting(environment, "GROK_HOME") {
        Some(home) => PathBuf::from(home),
        None => {
            let user = setting(environment, HOME_VARIABLE).ok_or(Error::NoSignIn)?;
            PathBuf::from(user).join(".grok")
        }
    };
    let saved = document(&file(&home.join("auth.json"))?)?;
    let token = text(&saved.0["cursor::session"]["key"]);
    if token.is_empty() {
        return Err(Error::NoSignIn);
    }
    // The token changes when Grok renews it. Who it was issued to doesn't.
    let claims = claims(token);
    let claim = |name: &str| claims.as_ref()?.0[name].as_str().map(str::to_owned);
    let known = ["https://auth.x.ai", "https://authentication.cursor.sh"];
    let issuer = claim("iss").filter(|issuer| known.contains(&issuer.as_str()));
    let subject = claim("sub").filter(|subject| !subject.is_empty() && subject.trim() == subject);
    let account =
        |parts: &[&str]| AccountIdentity::from_verified_parts(AccountProvider::Grok, parts);
    Ok(match issuer.zip(subject) {
        Some((issuer, subject)) => account(&["oidc", &issuer, &subject]),
        None => account(&[token]),
    })
}

/// What a signed token says about itself.
pub(super) fn claims(token: &str) -> Option<Document> {
    let mut parts = token.split('.');
    let mut part = || {
        let bytes = URL_SAFE_NO_PAD.decode(parts.next()?).ok()?;
        document(&Zeroizing::new(bytes)).ok()
    };
    let (header, claims) = (part()?, part()?);
    let signed = !matches!(text(&header.0["alg"]), "" | "none");
    (signed && parts.next().is_some() && parts.next().is_none()).then_some(claims)
}

fn read_with(source: Source, environment: &Environment) -> Result<Credential, Error> {
    let set = |name: &str| setting(environment, name);
    if !matches_region(source, &set) {
        return Err(Error::NoSignIn);
    }
    if let Some(key) = variables(source).iter().find_map(|name| set(name)) {
        let mut credential = Credential::new(key, String::new());
        if source == Source::ZaiTeam {
            credential.team = Team {
                organization: set("ZAI_TEAM_ORGANIZATION_ID").unwrap_or_default(),
                project: set("ZAI_TEAM_PROJECT_ID").unwrap_or_default(),
            };
        }
        return usable(source, credential);
    }
    let home = || set(HOME_VARIABLE).map(PathBuf::from).ok_or(Error::NoSignIn);
    let (key, workspace) = match source {
        Source::OpenCode => return usable(source, opencode(&set, home)?),
        Source::Cline => (cline(&cline_file(&set, home)?)?, String::new()),
        Source::Factory => (factory(&home()?.join(".factory/.env"))?, String::new()),
        Source::Hermes => (hermes::token(&set, &home()?)?, String::new()),
        Source::MiniMaxCode(region) => {
            let token = minimax_code::token(region, &set, &home()?)?;
            (token, String::new())
        }
        Source::Web(web::Provider::Cursor) => (cursor(&set, home)?, String::new()),
        Source::Web(web) => workbuddy(web, &set, home)?,
        _ => return Err(Error::NoSignIn),
    };
    usable(source, Credential::new(key, workspace))
}

fn usable(source: Source, credential: Credential) -> Result<Credential, Error> {
    let fits = credential.key.len() <= MAX_KEY_LENGTH && credential.fits(source);
    fits.then_some(credential).ok_or(Error::NoSignIn)
}

/// A key from the environment belongs to one region. It is never tried in the other,
/// and a Copilot token for an Enterprise server is not sent to github.com.
fn matches_region(source: Source, set: &dyn Fn(&str) -> Option<String>) -> bool {
    let first = |names: &[&str]| {
        let value = names.iter().find_map(|name| set(name));
        value.unwrap_or_default().to_ascii_lowercase()
    };
    match source {
        Source::ZaiGlobal | Source::ZaiChina => {
            let region = first(&[
                "TOKEN_MONITOR_ZAI_API_REGION",
                "ZAI_API_REGION",
                "Z_AI_API_REGION",
                "Z_AI_API_HOST",
                "ZAI_API_HOST",
            ]);
            let china = matches!(region.as_str(), "bigmodel" | "bigmodel-cn" | "cn" | "china")
                || region.contains("bigmodel.cn");
            china == (source == Source::ZaiChina)
        }
        Source::MiniMax | Source::MiniMaxCn => {
            let region = first(&[
                "TOKEN_MONITOR_MINIMAX_API_REGION",
                "MINIMAX_API_REGION",
                "MINIMAX_API_HOST",
            ]);
            let china = matches!(region.as_str(), "minimaxi" | "minimaxi-cn" | "cn" | "china")
                || region.contains("minimaxi.com");
            china == (source == Source::MiniMaxCn)
        }
        Source::Copilot => first(&["COPILOT_ENTERPRISE_HOST", "GITHUB_ENTERPRISE_HOST"]).is_empty(),
        _ => true,
    }
}

/// A parsed file whose text is cleared, because these files also hold other credentials.
pub(super) struct Document(pub(super) Value);

impl Drop for Document {
    fn drop(&mut self) {
        fn clear(value: &mut Value) {
            match value {
                Value::String(text) => text.zeroize(),
                Value::Array(items) => items.iter_mut().for_each(clear),
                Value::Object(fields) => fields.values_mut().for_each(clear),
                _ => (),
            }
        }
        clear(&mut self.0);
    }
}

/// A file outside this computer's drives, or behind a link, counts as missing.
fn file(path: &Path) -> Result<Zeroizing<Vec<u8>>, Error> {
    if path.parent().and_then(local_directory) != Some(true) {
        return Err(Error::NoSignIn);
    }
    match read_local_file(path, FILE_LIMIT) {
        Ok(Some(bytes)) => Ok(Zeroizing::new(bytes)),
        Ok(None) => Err(Error::NoSignIn),
        Err(error) if error.kind() == std::io::ErrorKind::NotADirectory => Err(Error::NoSignIn),
        Err(_) => Err(Error::Unavailable),
    }
}

/// The same rule for a database, which SQLite opens itself.
fn is_plain(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|file| file.is_file())
        && path.parent().and_then(local_directory) == Some(true)
}

pub(super) fn document(bytes: &[u8]) -> Result<Document, Error> {
    let value = serde_json::from_slice(bytes).map_err(|_| Error::NoSignIn)?;
    Ok(Document(value))
}

fn text(value: &Value) -> &str {
    value.as_str().map_or("", clean)
}

/// Without the spaces and the pair of quotes a copied value can have around it.
fn clean(value: &str) -> &str {
    let value = value.trim();
    let bare = ['"', '\''].into_iter().find_map(|quote| {
        let inner = value.strip_prefix(quote)?;
        inner.strip_suffix(quote)
    });
    bare.unwrap_or(value).trim()
}

/// The Go key, or the Console sign-in that OpenCode 2.x can use in its place.
fn opencode(
    set: &dyn Fn(&str) -> Option<String>,
    home: impl FnOnce() -> Result<PathBuf, Error>,
) -> Result<Credential, Error> {
    let key = |auth: &Document, checked: bool| {
        let entry = &auth.0["opencode-go"];
        let kind = text(&entry["type"]);
        if kind != "api" && (checked || !kind.is_empty()) {
            return Err(Error::NoSignIn);
        }
        Ok(Credential::new(text(&entry["key"]).into(), String::new()))
    };
    // OpenCode uses this in place of what it saved, not beside it.
    let given = set("OPENCODE_AUTH_CONTENT").map(Zeroizing::new);
    if let Some(given) = given.and_then(|given| document(given.as_bytes()).ok()) {
        return key(&given, false);
    }
    let data = opencode_data(set, home)?;
    match opencode_database(set, &data) {
        Some(saved) => saved,
        None => key(&document(&file(&data.join("auth.json"))?)?, true),
    }
}

fn opencode_data(
    set: &dyn Fn(&str) -> Option<String>,
    home: impl FnOnce() -> Result<PathBuf, Error>,
) -> Result<PathBuf, Error> {
    let data = match set("XDG_DATA_HOME") {
        Some(data) => PathBuf::from(data),
        None => home()?.join(".local/share"),
    };
    Ok(data.join("opencode"))
}

/// The databases with the messages of OpenCode, on this computer's own drives.
pub(super) fn opencode_files() -> Vec<PathBuf> {
    opencode_files_with(&|name| std::env::var(name).ok())
}

fn opencode_files_with(environment: &Environment) -> Vec<PathBuf> {
    let set = |name: &str| setting(environment, name);
    let home = || set(HOME_VARIABLE).map(PathBuf::from).ok_or(Error::NoSignIn);
    let Ok(data) = opencode_data(&set, home) else {
        return Vec::new();
    };
    let plain = |path: &PathBuf| {
        path.parent().and_then(local_directory) == Some(true)
            && path.symlink_metadata().is_ok_and(|file| file.is_file())
    };
    if let Some(chosen) = set("OPENCODE_DB") {
        let chosen = data.join(chosen);
        return if plain(&chosen) {
            vec![chosen]
        } else {
            Vec::new()
        };
    }
    if local_directory(&data) != Some(true) {
        return Vec::new();
    }
    let entries = data.read_dir().into_iter().flatten().flatten();
    let named = entries.filter(|entry| {
        let name = entry.file_name();
        let name = name.to_str().and_then(|name| name.strip_suffix(".db"));
        name.is_some_and(|name| {
            let channel = name.strip_prefix("opencode-");
            name == "opencode"
                || channel.is_some_and(|part| {
                    let fits = |b: u8| b.is_ascii_alphanumeric() || b"._-".contains(&b);
                    !part.is_empty() && part.bytes().all(fits)
                })
        })
    });
    let mut files: Vec<_> = named.map(|entry| entry.path()).filter(plain).collect();
    files.sort();
    files
}

/// `None` without a 2.x database. One without a sign-in for Go is still the answer: the
/// older file can belong to another account.
fn opencode_database(
    set: &dyn Fn(&str) -> Option<String>,
    data: &Path,
) -> Option<Result<Credential, Error>> {
    let path = match set("OPENCODE_DB") {
        Some(memory) if memory == ":memory:" => return Some(Err(Error::NoSignIn)),
        Some(path) => data.join(path),
        // The store of a development build counts only when there is no other.
        None => ["opencode.db", "opencode-local.db"]
            .map(|name| data.join(name))
            .into_iter()
            .find(|path| path.symlink_metadata().is_ok())?,
    };
    if !is_plain(&path) {
        return None;
    }
    let saved = opencode_credentials(&path, ["opencode-go", "opencode"])?;
    let [go, console] = saved.map(|value| document(value?.as_bytes()).ok());
    if let Some(go) = go
        && matches!(text(&go.0["type"]), "api" | "key")
        && !text(&go.0["key"]).is_empty()
    {
        let key = text(&go.0["key"]).into();
        return Some(Ok(Credential::new(key, String::new())));
    }
    Some(
        console
            .ok_or(Error::NoSignIn)
            .and_then(|own| console_sign_in(&own.0)),
    )
}

/// The Console sign-in names the organization whose Go plan it uses.
fn console_sign_in(saved: &Value) -> Result<Credential, Error> {
    let about = &saved["metadata"];
    let organization = about["orgID"].as_str().unwrap_or_default();
    let site = about.get("server").map_or(OPENCODE, text);
    let own = site
        .strip_prefix(OPENCODE)
        .is_some_and(|rest| rest.is_empty() || rest == "/");
    if saved["type"] != "oauth" || !own || !valid_id(organization) {
        return Err(Error::NoSignIn);
    }
    let expires = super::readings::number(&saved["expires"]).filter(|at| *at != 0.0);
    if expires.is_some_and(|at| at <= Utc::now().timestamp_millis() as f64) {
        return Err(Error::Unauthorized);
    }
    let access = saved["access"].as_str().unwrap_or_default();
    let mut credential = Credential::new(access.into(), String::new());
    credential.team.organization = organization.into();
    Ok(credential)
}

fn cline_file(
    set: &dyn Fn(&str) -> Option<String>,
    home: impl FnOnce() -> Result<PathBuf, Error>,
) -> Result<PathBuf, Error> {
    let data = if let Some(sessions) = set("CLINE_SESSION_DATA_DIR") {
        let sessions = PathBuf::from(sessions);
        sessions.parent().ok_or(Error::NoSignIn)?.to_owned()
    } else if let Some(data) = set("CLINE_DATA_DIR") {
        data.into()
    } else if let Some(cline) = set("CLINE_DIR") {
        PathBuf::from(cline).join("data")
    } else {
        home()?.join(".cline/data")
    };
    Ok(data.join("settings/providers.json"))
}

fn cline(path: &Path) -> Result<String, Error> {
    let saved = document(&file(path)?)?;
    let tokens = ["cline", "cline-pass"]
        .map(|id| text(&saved.0["providers"][id]["settings"]["auth"]["accessToken"]));
    let token = tokens.into_iter().find(|token| !token.is_empty());
    let token = token.ok_or(Error::ClineSignedOut)?;
    let prefix = token.get(..7).unwrap_or_default();
    Ok(if prefix.eq_ignore_ascii_case("workos:") {
        format!("workos:{}", &token[7..])
    } else {
        format!("workos:{token}")
    })
}

fn factory(path: &Path) -> Result<String, Error> {
    let bytes = file(path)?;
    let lines = std::str::from_utf8(&bytes).map_err(|_| Error::NoSignIn)?;
    let value = lines.lines().find_map(|line| {
        let line = line.trim();
        let line = line
            .strip_prefix("export")
            .filter(|rest| rest.starts_with([' ', '\t']))
            .map_or(line, str::trim_start);
        let value = line.strip_prefix("FACTORY_API_KEY")?.trim_start();
        let value = value.strip_prefix('=')?;
        // A comment starts at a # after a space.
        let end = value
            .match_indices('#')
            .find(|(at, _)| value[..*at].ends_with([' ', '\t']))
            .map_or(value.len(), |(at, _)| at);
        Some(clean(&value[..end])).filter(|value| !value.is_empty())
    });
    value.map(str::to_owned).ok_or(Error::NoSignIn)
}

/// The session of the Cursor app, as the cookie of its site. Some versions encrypt it for
/// themselves. Then it isn't a signed token and is left alone.
fn cursor(
    set: &dyn Fn(&str) -> Option<String>,
    home: impl FnOnce() -> Result<PathBuf, Error>,
) -> Result<String, Error> {
    let data = match set(ROAMING_VARIABLE) {
        Some(data) => PathBuf::from(data),
        None => home()?.join(ROAMING_FOLDER),
    };
    let path = data.join("Cursor/User/globalStorage/state.vscdb");
    let token = is_plain(&path).then(|| editor_state(&path, "cursorAuth/accessToken"));
    let token = token.flatten().ok_or(Error::NoSignIn)?;
    let token = clean(&token);
    let claims = claims(token).ok_or(Error::NoSignIn)?;
    let subject = claims.0["sub"].as_str().unwrap_or_default();
    let user = subject.find("user_").map(|at| &subject[at..]);
    let user = user.filter(|user| valid_id(user)).ok_or(Error::NoSignIn)?;
    let ends = super::readings::number(&claims.0["exp"]);
    if ends.is_some_and(|at| at <= Utc::now().timestamp() as f64) {
        return Err(Error::Unauthorized);
    }
    Ok(format!("WorkosCursorSessionToken={user}%3A%3A{token}"))
}

/// The WorkBuddy app's own session: its token, and the enterprise and user it belongs to.
fn workbuddy(
    web: web::Provider,
    set: &dyn Fn(&str) -> Option<String>,
    home: impl Fn() -> Result<PathBuf, Error>,
) -> Result<(String, String), Error> {
    let international = web == web::Provider::WorkBuddyInternational;
    let name = if international {
        "workbuddy-desktop-ai.info"
    } else {
        "workbuddy-desktop.info"
    };
    for (variable, folder) in [
        (LOCAL_VARIABLE, LOCAL_FOLDER),
        (ROAMING_VARIABLE, ROAMING_FOLDER),
    ] {
        let root = match set(variable) {
            Some(root) => PathBuf::from(root),
            None => home()?.join(folder),
        };
        let directory = root.join("CodeBuddyExtension/Data/Public/auth");
        if local_directory(&directory) != Some(true) {
            continue;
        }
        let logged_out = directory.join(format!("{name}.logged-out"));
        if std::fs::symlink_metadata(logged_out).is_ok() {
            return Err(Error::Unauthorized);
        }
        let saved = match file(&directory.join(name)) {
            Err(Error::NoSignIn) => continue,
            saved => document(&saved?)?,
        };
        let (auth, account) = (&saved.0["auth"], &saved.0["account"]);
        // A newer app seals the token for itself. That is an object, not text.
        let token = text(&auth["accessToken"]);
        let user = text(&account["uid"]);
        let domain = text(&auth["domain"]).to_ascii_lowercase();
        let other = |site: &str| domain == site || domain.ends_with(&format!(".{site}"));
        let own = if international {
            matches!(domain.as_str(), "" | "workbuddy.ai" | "www.workbuddy.ai")
        } else {
            !other("workbuddy.ai") && !other("codebuddy.ai")
        };
        if own && auth["accessToken"].get("$wbEncrypted").is_some() {
            return Err(Error::AppSessionEncrypted);
        }
        if token.is_empty() || user.is_empty() || !own {
            return Err(Error::NoSignIn);
        }
        let expires = super::readings::number(&auth["expiresAt"]);
        if expires.is_some_and(|at| at <= (Utc::now().timestamp_millis() + 30_000) as f64) {
            return Err(Error::Unauthorized);
        }
        let enterprise = text(&account["enterpriseId"]);
        let workspace = if enterprise.is_empty() {
            String::new()
        } else {
            format!("{enterprise}/{user}")
        };
        return Ok((token.into(), workspace));
    }
    Err(Error::NoSignIn)
}

#[cfg(test)]
mod tests;
