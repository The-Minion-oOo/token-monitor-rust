use super::{LatestSnapshot, ServerState, authorized, reply, settled, unauthorized, unavailable};
use axum::body::Bytes;
use axum::extract::{FromRequest, Path, Request, State};
use axum::response::Response;
use chrono::{DateTime, Local, SecondsFormat, Utc};
use http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use unicode_general_category::{GeneralCategory, get_general_category};
use unicode_normalization::UnicodeNormalization;

const MAX_REVISION: u64 = (1 << 53) - 1;
const MAX_ENTRIES: usize = 4096;
pub(super) const WAIT: Duration = Duration::from_secs(15);
pub(crate) const FILE: &str = "hub-shared-settings.json";

pub(crate) const PROVIDERS: &[&str] = &[
    "claude",
    "codex",
    "opencode",
    "hermes",
    "cursor",
    "antigravity",
    "cline",
    "factory",
    "kimi",
    "grok",
    "copilot",
    "zed",
    "commandcode",
    "mimo",
    "muse",
    "zai",
    "zaiteam",
    "kiro",
    "workbuddy",
    "qoder",
    "deepseek",
    "devin",
    "minimax",
    "mistral",
    "gemini",
    "typesafe",
    "openrouter",
    "volcengine",
    "ollama",
    "trae",
    "alibaba",
    "stepfun",
    "notion",
    "manus",
    "hark",
    "opendesign",
    "vercel",
    "thirdparty",
];

pub(crate) const RATES: [&str; 5] = [
    "inputPerM",
    "outputPerM",
    "cacheReadPerM",
    "cacheWritePerM",
    "cacheWrite1hPerM",
];

#[derive(Clone, Copy, Debug, Eq, Ord, PartialOrd, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Kind {
    ModelAliases,
    CustomPricing,
    LimitAccountPresentation,
}

impl Kind {
    pub(crate) const ALL: [Self; 3] = [
        Self::ModelAliases,
        Self::CustomPricing,
        Self::LimitAccountPresentation,
    ];

    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::ModelAliases => "modelAliases",
            Self::CustomPricing => "customPricing",
            Self::LimitAccountPresentation => "limitAccountPresentation",
        }
    }

    fn from_key(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == value)
    }

    #[cfg(desktop)]
    pub(crate) fn empty(self) -> Value {
        match self {
            Self::ModelAliases => json!({"modelAliases":{},"modelAliasGrouping":"off"}),
            Self::CustomPricing => json!([]),
            Self::LimitAccountPresentation => json!({}),
        }
    }

    pub(crate) fn normalize(self, value: &Value) -> Result<Value, &'static str> {
        match self {
            Self::ModelAliases => normalize_aliases(value),
            Self::CustomPricing => normalize_prices(value),
            Self::LimitAccountPresentation => normalize_accounts(value),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Document {
    pub version: u8,
    pub revision: u64,
    pub updated_at: String,
    pub value: Value,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            version: 1,
            revision: 0,
            updated_at: String::new(),
            value: Value::Null,
        }
    }
}

impl Document {
    fn response(&self, conflict: bool) -> Value {
        let mut body = json!(self);
        if conflict {
            body["error"] = "stale_write".into();
        } else {
            body["ok"] = true.into();
        }
        body
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Edit {
    pub base_revision: u64,
    pub value: Value,
}

#[derive(Clone, Default)]
pub(super) struct Store {
    path: Option<Arc<PathBuf>>,
    records: Arc<BTreeMap<Kind, Document>>,
    damaged: bool,
}

impl Store {
    pub(super) fn open(path: Option<PathBuf>) -> Self {
        let Some(path) = path else {
            return Self::default();
        };
        let loaded = crate::profile_json::read::<BTreeMap<Kind, Document>>(&path)
            .ok()
            .filter(|records| {
                records.iter().all(|(&kind, document)| {
                    document.version == 1
                        && (1..=MAX_REVISION).contains(&document.revision)
                        && DateTime::parse_from_rfc3339(&document.updated_at).is_ok()
                        && kind
                            .normalize(&document.value)
                            .is_ok_and(|value| value == document.value)
                })
            });
        Self {
            damaged: loaded.is_none(),
            records: Arc::new(loaded.unwrap_or_default()),
            path: Some(Arc::new(path)),
        }
    }

    pub(super) fn revision_map(&self) -> Value {
        Value::Object(
            Kind::ALL
                .into_iter()
                .map(|kind| {
                    (
                        kind.key().into(),
                        self.records.get(&kind).map_or(0, |doc| doc.revision).into(),
                    )
                })
                .collect(),
        )
    }

    /// The names and plans of the accounts in the limits.
    pub(super) fn accounts(&self) -> &Value {
        let document = self.records.get(&Kind::LimitAccountPresentation);
        document.map_or(&Value::Null, |document| &document.value)
    }

    fn get(&self, kind: Kind) -> Result<Document, Fault> {
        if self.damaged {
            return Err(Fault::SaveFailed);
        }
        Ok(self.records.get(&kind).cloned().unwrap_or_default())
    }

    fn put(&mut self, kind: Kind, edit: Edit) -> Result<Document, Fault> {
        if edit.base_revision > MAX_REVISION {
            return Err(Fault::BadRequest(
                "Base revision must be a non-negative safe integer.",
            ));
        }
        let value = kind.normalize(&edit.value).map_err(Fault::BadRequest)?;
        let current = self.get(kind)?;
        if current.revision != edit.base_revision {
            return Err(Fault::Conflict(current));
        }
        let revision = current
            .revision
            .checked_add(1)
            .filter(|revision| *revision <= MAX_REVISION)
            .ok_or(Fault::SaveFailed)?;
        let next = Document {
            version: 1,
            revision,
            updated_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            value,
        };
        let mut records = (*self.records).clone();
        records.insert(kind, next.clone());
        if let Some(path) = self.path.as_deref() {
            crate::profile_json::write(path, &records).map_err(|_| Fault::SaveFailed)?;
        }
        self.records = Arc::new(records);
        Ok(next)
    }
}

enum Fault {
    BadRequest(&'static str),
    Conflict(Document),
    SaveFailed,
}

impl Fault {
    fn response(self) -> Response {
        match self {
            Self::BadRequest(message) => reply(
                StatusCode::BAD_REQUEST,
                json!({"error":"bad_request","message":message}),
            ),
            Self::Conflict(document) => reply(StatusCode::CONFLICT, document.response(true)),
            Self::SaveFailed => reply(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({"error":"settings_unavailable"}),
            ),
        }
    }
}

fn fields<'a>(value: &'a Value, allowed: &[&str]) -> Result<&'a Map<String, Value>, &'static str> {
    value
        .as_object()
        .filter(|object| object.keys().all(|key| allowed.contains(&key.as_str())))
        .ok_or("The document contains unsupported fields.")
}

fn whitespace(ch: char) -> bool {
    (ch.is_whitespace() && ch != '\u{0085}') || ch == '\u{feff}'
}

pub(super) fn trim(value: &str) -> &str {
    value.trim_matches(whitespace)
}

fn model(value: &str) -> Result<&str, &'static str> {
    let clean = trim(value);
    (!clean.is_empty() && clean.encode_utf16().count() <= 256)
        .then_some(clean)
        .ok_or("Model names must have 1 to 256 characters.")
}

pub(crate) fn alias_key(value: &str) -> String {
    let mut result = String::new();
    let mut separator = false;
    for ch in value.to_lowercase().chars() {
        if matches!(ch, '.' | '_' | '-') || whitespace(ch) {
            separator |= !result.is_empty();
        } else {
            if std::mem::take(&mut separator) {
                result.push('-');
            }
            result.push(ch);
        }
    }
    result
}

fn normalize_aliases(value: &Value) -> Result<Value, &'static str> {
    fields(value, &["modelAliases", "modelAliasGrouping"])?;
    let grouping = value["modelAliasGrouping"]
        .as_str()
        .filter(|name| matches!(*name, "off" | "duplicates" | "prefix"))
        .ok_or("Use off, duplicates, or prefix for model alias grouping.")?;
    let source = value["modelAliases"]
        .as_object()
        .filter(|aliases| aliases.len() <= MAX_ENTRIES)
        .ok_or("Model aliases must be a map of up to 4,096 entries.")?;
    let mut aliases = Vec::with_capacity(source.len());
    let mut keys = BTreeSet::new();
    for (name, target) in source {
        let name = model(name)?;
        let target = model(
            target
                .as_str()
                .ok_or("Model aliases require a target name.")?,
        )?;
        let key = alias_key(name);
        if key.is_empty() || key == alias_key(target) || !keys.insert(key) {
            return Err("Duplicate or self-referencing model alias.");
        }
        aliases.push((name, target));
    }
    aliases.sort_by(|left, right| left.0.encode_utf16().cmp(right.0.encode_utf16()));
    Ok(
        json!({"modelAliases":aliases.into_iter().map(|(key, value)| (key.to_owned(), value.into())).collect::<Map<String, Value>>(), "modelAliasGrouping":grouping}),
    )
}

fn normalize_prices(value: &Value) -> Result<Value, &'static str> {
    let source = value
        .as_array()
        .filter(|prices| prices.len() <= MAX_ENTRIES)
        .ok_or("Custom pricing must contain up to 4,096 rates.")?;
    let mut prices = Vec::with_capacity(source.len());
    let mut models = BTreeSet::new();
    let allowed = ["modelId", RATES[0], RATES[1], RATES[2], RATES[3], RATES[4]];
    for row in source {
        fields(row, &allowed)?;
        let model = model(
            row["modelId"]
                .as_str()
                .ok_or("Custom pricing requires a model ID.")?,
        )?;
        if !models.insert(model) {
            return Err("Duplicate custom pricing model.");
        }
        let mut rules = json!({"modelId":model});
        for key in RATES {
            let value = &row[key];
            if value.is_null() || value == "" {
                continue;
            }
            let rate = value
                .as_f64()
                .filter(|rate| rate.is_finite() && *rate >= 0.0)
                .ok_or("Unit rates must be non-negative numbers.")?;
            rules[key] = json!(rate);
        }
        if rules["inputPerM"].is_null() && rules["outputPerM"].is_null() {
            return Err("Custom pricing requires an input or output unit rate.");
        }
        prices.push((model, rules));
    }
    prices.sort_by(|left, right| left.0.encode_utf16().cmp(right.0.encode_utf16()));
    Ok(prices
        .into_iter()
        .map(|(_, value)| value)
        .collect::<Vec<_>>()
        .into())
}

fn account_key(key: &str) -> bool {
    !key.is_empty() && key.encode_utf16().count() <= 256 && trim(key) == key
}

/// A letter, a mark or a digit of any script.
pub(super) fn word(ch: char) -> bool {
    use GeneralCategory::*;
    matches!(
        get_general_category(ch),
        LowercaseLetter
            | ModifierLetter
            | OtherLetter
            | TitlecaseLetter
            | UppercaseLetter
            | EnclosingMark
            | NonspacingMark
            | SpacingMark
            | DecimalNumber
            | LetterNumber
            | OtherNumber
    )
}

/// A name a person chose. Unlike a label from a provider it can be an email address, which
/// stays as typed: without some of its characters it would be another address.
fn account_name(name: &str) -> Option<String> {
    let raw: String = trim(name).nfc().collect();
    if name.encode_utf16().count() > 256 || !raw.contains('@') {
        return account_label(name);
    }
    let (local, domain) = raw.split_once('@')?;
    let fits = |part: &str, marks: &str| {
        !part.is_empty() && part.chars().all(|ch| marks.contains(ch) || word(ch))
    };
    let email = fits(local, "!#$%&'*+/=?^_`{|}~.-") && fits(domain, ".-");
    (email && raw.chars().count() <= 64).then_some(raw)
}

/// Whether text holds an email or web address, also one in full-width letters. It is no name or
/// plan then, and no device sends it.
pub(crate) fn has_address(text: &str) -> bool {
    let folded = text.nfkc().collect::<String>().to_ascii_lowercase();
    ["@", "http://", "https://"]
        .iter()
        .any(|mark| folded.contains(mark))
}

pub(super) fn account_label(label: &str) -> Option<String> {
    if label.encode_utf16().count() > 256 {
        return None;
    }
    let raw = trim(label);
    if raw.is_empty() {
        return Some(String::new());
    }
    if has_address(raw) {
        return None;
    }
    let cleaned: String = raw
        .nfc()
        .filter(|&ch| " +._-".contains(ch) || word(ch))
        .collect();
    let clean: String = cleaned
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .nfc()
        .collect();
    (!clean.is_empty() && clean.chars().count() <= 32).then_some(clean)
}

fn normalize_labels(
    value: &Value,
    clean: fn(&str) -> Option<String>,
) -> Result<Map<String, Value>, &'static str> {
    let labels = value
        .as_object()
        .filter(|labels| labels.len() <= 200)
        .ok_or("Account labels must be a map of up to 200 entries.")?;
    labels
        .iter()
        .map(|(key, label)| {
            let label = label
                .as_str()
                .and_then(clean)
                .filter(|_| account_key(key))
                .ok_or("Use a short account name or an email address, without a link.")?;
            Ok((key.clone(), label.into()))
        })
        .collect()
}

fn normalize_accounts(value: &Value) -> Result<Value, &'static str> {
    let source = value
        .as_object()
        .filter(|groups| groups.len() <= PROVIDERS.len())
        .ok_or("Account labels must be grouped by provider.")?;
    let mut ordered: Vec<_> = source.iter().collect();
    ordered.sort_by_key(|(left, _)| *left);
    let mut groups = Map::new();
    for (id, item) in ordered {
        if !PROVIDERS.contains(&id.as_str()) {
            return Err("Unknown account provider.");
        }
        let allowed: &[&str] = if id == "antigravity" {
            &["labels", "order", "planLabels"]
        } else {
            &["labels", "order"]
        };
        fields(item, allowed)?;
        let labels = normalize_labels(&item["labels"], account_name)?;
        let mut seen = BTreeSet::new();
        let order = item["order"]
            .as_array()
            .filter(|order| {
                order.len() <= 200
                    && order.iter().all(|key| {
                        key.as_str()
                            .is_some_and(|key| account_key(key) && seen.insert(key))
                    })
            })
            .ok_or("Account order must contain unique account keys.")?;
        let mut result = json!({"labels":labels,"order":order});
        if let Some(plans) = item.get("planLabels") {
            let plans = normalize_labels(plans, account_label)?;
            if !plans.is_empty() {
                result["planLabels"] = plans.into();
            }
        }
        groups.insert(id.clone(), result);
    }
    Ok(groups.into())
}

fn unavailable_kind() -> Response {
    reply(StatusCode::NOT_FOUND, json!({"error":"not_found"}))
}

pub(super) async fn capabilities(State(state): State<ServerState>, headers: HeaderMap) -> Response {
    let mut changes = state.latest.subscribe();
    let Some(latest) = settled(&mut changes).await else {
        return unavailable();
    };
    if !authorized(&headers, &latest.secret) {
        return unauthorized();
    }
    reply(
        StatusCode::OK,
        json!({"ok":true,"version":1,"sharedSettings":true,
        "sessionTitles":{"enabled":latest.titles.enabled(),"scopedCleanup":true}}),
    )
}

pub(super) async fn get(
    State(state): State<ServerState>,
    Path(name): Path<String>,
    headers: HeaderMap,
) -> Response {
    let latest = state.latest.borrow();
    if !authorized(&headers, &latest.secret) {
        return unauthorized();
    }
    let Some(kind) = Kind::from_key(&name) else {
        return unavailable_kind();
    };
    match latest.shared_settings.get(kind) {
        Ok(document) => reply(StatusCode::OK, document.response(false)),
        Err(fault) => fault.response(),
    }
}

/// An answer that changes nothing.
pub(super) struct Refusal(pub Response);

/// Reads a write to what the devices share, and publishes the change it makes.
pub(super) async fn edit(
    state: ServerState,
    request: Request,
    apply: impl FnOnce(&mut LatestSnapshot, &Bytes) -> Result<Response, Refusal> + Send + 'static,
) -> Response {
    let credential = {
        let latest = state.latest.borrow();
        if !authorized(request.headers(), &latest.secret) {
            return unauthorized();
        }
        Arc::clone(&latest.secret)
    };
    let Ok(permit) = state.upload_slots.clone().try_acquire_owned() else {
        return reply(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error":"settings_busy"}),
        );
    };
    let body = match tokio::time::timeout(WAIT, Bytes::from_request(request, &state)).await {
        Ok(Ok(body)) => body,
        Ok(Err(error)) => return reply(error.status(), json!({"error":"bad_request"})),
        Err(_) => {
            return reply(
                StatusCode::REQUEST_TIMEOUT,
                json!({"error":"upload_timeout"}),
            );
        }
    };
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let mut answer = None;
        state.change(|latest, uploads| {
            if !Arc::ptr_eq(&latest.secret, &credential) {
                return false;
            }
            match apply(latest, &body) {
                Ok(saved) => answer = Some(saved),
                Err(Refusal(refused)) => {
                    answer = Some(refused);
                    return false;
                }
            }
            latest.refresh(Local::now().date_naive(), Utc::now(), uploads)
        });
        answer.unwrap_or_else(unauthorized)
    })
    .await
    .unwrap_or_else(|_| Fault::SaveFailed.response())
}

pub(super) async fn put(
    State(state): State<ServerState>,
    Path(name): Path<String>,
    request: Request,
) -> Response {
    let known = Kind::from_key(&name);
    edit(state, request, move |latest, body| {
        let kind = known.ok_or_else(|| Refusal(unavailable_kind()))?;
        let edit = serde_json::from_slice(body)
            .map_err(|_| Fault::BadRequest("Use baseRevision and value."))
            .and_then(|edit| latest.shared_settings.put(kind, edit));
        match edit {
            Ok(document) => Ok(reply(StatusCode::OK, document.response(false))),
            Err(fault) => Err(Refusal(fault.response())),
        }
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_account_can_be_named_with_an_email_address() {
        let long = format!("{}@example.com", "a".repeat(52));
        let named = |group: &str, name: &str| {
            let accounts =
                json!({"antigravity": {"labels": {}, "order": [], (group): {"a": name}}});
            let value = Kind::LimitAccountPresentation.normalize(&accounts).ok()?;
            Some(value["antigravity"][group]["a"].as_str()?.to_owned())
        };
        for name in ["First.Last+x@example.com", "tag/it@example.com", &long] {
            assert_eq!(named("labels", &format!(" {name} ")).as_deref(), Some(name));
        }
        for name in [
            &format!("a{long}"),
            "a b@example.com",
            "a@b@example.com",
            "@example.com",
            "https://a@example.com",
            "Work (a@example.com)",
        ] {
            assert_eq!(named("labels", name), None, "{name}");
        }
        assert_eq!(named("labels", "Work!").as_deref(), Some("Work"));
        // A plan name comes from the provider.
        assert_eq!(named("planLabels", "a@example.com"), None);
    }

    #[test]
    fn normalized_account_labels_and_explicit_clears_survive_restart() {
        let directory = std::env::temp_dir().join(format!(
            "token-monitor-hub-settings-{}",
            uuid::Uuid::new_v4()
        ));
        let path = directory.join(FILE);
        let kind = Kind::LimitAccountPresentation;
        let mut store = Store::open(Some(path.clone()));
        let next = store.put(kind, Edit { base_revision: 0, value: json!({
            "antigravity":{"labels":{"account":"e!\u{0301}"},"order":["account"],"planLabels":{"account":""}}
        })}).ok().unwrap();
        assert_eq!(next.value["antigravity"]["labels"]["account"], "é");
        assert_eq!(next.value["antigravity"]["planLabels"]["account"], "");
        drop(store);
        let reopened = Store::open(Some(path.clone()));
        assert_eq!(reopened.get(kind).ok().unwrap(), next);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }
}
