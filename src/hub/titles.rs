use super::{ServerState, authorized, reply, unauthorized, uploads};
use axum::body::to_bytes;
use axum::extract::{Path as RoutePath, Request, State};
use axum::response::Response;
use chrono::{Local, Utc};
use http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use uuid::{Uuid, Variant, Version};

pub(super) const FILE: &str = "hub-session-title-policies.json";
const MAX_GENERATION: u64 = (1 << 53) - 1;
const MAX_SCOPES: usize = 2048;
const BODY_BYTES: usize = 2048;
const BODY_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_TITLE_CHARS: usize = 160;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    enabled: bool,
    generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    owner: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Policies {
    version: u8,
    devices: BTreeMap<String, Policy>,
}

impl Default for Policies {
    fn default() -> Self {
        Self {
            version: 1,
            devices: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Store {
    enabled: bool,
    path: Option<PathBuf>,
    policies: Option<Arc<Policies>>,
}

impl Store {
    pub(super) fn open(directory: Option<&Path>, enabled: bool) -> Self {
        let path = directory.map(|path| path.join(FILE));
        let policies = match &path {
            Some(path) => crate::profile_json::read::<Policies>(path)
                .ok()
                .filter(valid_policies),
            None => Some(Policies::default()),
        };
        let mut store = Self {
            enabled: false,
            path,
            policies: policies.map(Arc::new),
        };
        store.accept(enabled);
        store
    }

    pub(super) fn accept(&mut self, enabled: bool) {
        self.enabled = enabled && self.path.is_some() && self.policies.is_some();
        if !enabled && self.suspend_all().is_err() {
            self.policies = None;
        }
    }

    pub(super) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(super) fn permits(&self, device: &str, generation: Option<u64>) -> bool {
        self.enabled
            && generation.is_some_and(|generation| {
                self.policies
                    .as_ref()
                    .and_then(|policies| policies.devices.get(device))
                    .is_some_and(|policy| policy.enabled && generation == policy.generation)
            })
    }

    fn update(&mut self, device: &str, request: Claim) -> Result<(Policy, bool), Fault> {
        if request.enabled && !self.enabled() {
            return Err(Fault::Forbidden);
        }
        let stored = self.policies.as_ref().ok_or(Fault::Unavailable)?;
        let previous = stored.devices.get(device).cloned().unwrap_or_default();
        let (policy, changed) = decide(previous, request)?;
        if changed {
            if !stored.devices.contains_key(device) && stored.devices.len() >= MAX_SCOPES {
                return Err(Fault::Unavailable);
            }
            let mut next = (**stored).clone();
            next.devices.insert(device.to_owned(), policy.clone());
            self.save(next)?;
        }
        Ok((policy, changed))
    }

    pub(super) fn retire(&mut self, device: &str) -> Result<(), ()> {
        let stored = self.policies.as_ref().ok_or(())?;
        let Some(previous) = stored.devices.get(device).filter(|policy| policy.enabled) else {
            return Ok(());
        };
        let mut next = (**stored).clone();
        next.devices.insert(device.to_owned(), suspended(previous));
        self.save(next).map_err(|_| ())
    }

    fn suspend_all(&mut self) -> Result<(), Fault> {
        let Some(stored) = &self.policies else {
            return Ok(());
        };
        if !stored.devices.values().any(|policy| policy.enabled) {
            return Ok(());
        }
        let mut next = (**stored).clone();
        for policy in next.devices.values_mut().filter(|policy| policy.enabled) {
            *policy = suspended(policy);
        }
        self.save(next)
    }

    fn save(&mut self, next: Policies) -> Result<(), Fault> {
        if let Some(path) = &self.path {
            crate::profile_json::write(path, &next).map_err(|_| Fault::Unavailable)?;
        }
        self.policies = Some(Arc::new(next));
        Ok(())
    }
}

fn valid_policies(policies: &Policies) -> bool {
    policies.version == 1
        && policies.devices.len() <= MAX_SCOPES
        && policies.devices.iter().all(|(id, policy)| {
            uploads::valid_device(id)
                && policy.generation <= MAX_GENERATION
                && (!policy.enabled || policy.generation > 0)
                && policy.owner.as_deref().is_none_or(valid_owner)
        })
}

fn suspended(previous: &Policy) -> Policy {
    Policy {
        enabled: false,
        generation: previous.generation.saturating_add(1).min(MAX_GENERATION),
        owner: previous.owner.clone(),
    }
}

struct Claim {
    enabled: bool,
    owner: Option<String>,
    claim: bool,
}

fn valid_owner(text: &str) -> bool {
    Uuid::parse_str(text).is_ok_and(|owner| {
        owner.get_version() == Some(Version::Random)
            && owner.get_variant() == Variant::RFC4122
            && owner.to_string() == text
    })
}

fn parse(value: Value) -> Result<Claim, Fault> {
    let node = value.as_object().ok_or(Fault::BadRequest)?;
    if node
        .keys()
        .any(|key| !matches!(key.as_str(), "enabled" | "owner" | "claim"))
    {
        return Err(Fault::BadRequest);
    }
    let enabled = node
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or(Fault::BadRequest)?;
    let owner = node
        .get("owner")
        .map(|value| {
            let text = value.as_str().ok_or(Fault::BadRequest)?;
            valid_owner(text)
                .then(|| text.to_owned())
                .ok_or(Fault::BadRequest)
        })
        .transpose()?;
    let claim = match node.get("claim") {
        None => false,
        Some(value) if value == &Value::Bool(true) && owner.is_some() && enabled => true,
        _ => return Err(Fault::BadRequest),
    };
    Ok(Claim {
        enabled,
        owner,
        claim,
    })
}

fn decide(previous: Policy, request: Claim) -> Result<(Policy, bool), Fault> {
    if let Some(owner) = &request.owner
        && previous.owner.as_ref() != Some(owner)
    {
        if !request.enabled {
            return Ok((
                Policy {
                    owner: None,
                    ..previous
                },
                false,
            ));
        }
        if !request.claim {
            return Err(Fault::OwnerChanged);
        }
    }
    if request.enabled
        && previous.enabled
        && (request.owner.is_none() || previous.owner == request.owner)
    {
        return Ok((previous, false));
    }
    if previous.generation >= MAX_GENERATION {
        return Err(Fault::BadRequest);
    }
    Ok((
        Policy {
            enabled: request.enabled,
            generation: previous.generation + 1,
            owner: if request.enabled { request.owner } else { None },
        },
        true,
    ))
}

pub(super) fn claimed_generation(value: &Value) -> Option<u64> {
    let value = value.as_f64()?;
    (value.is_finite() && value >= 0.0 && value <= MAX_GENERATION as f64 && value.fract() == 0.0)
        .then_some(value as u64)
}

pub(crate) fn canonical_title(value: &Value) -> Option<String> {
    let mut title = String::new();
    let mut count = 0;
    let mut space = false;
    for ch in value.as_str()?.chars() {
        if ch == '\u{feff}' || ch.is_whitespace() {
            space = count > 0;
            continue;
        }
        if ch.is_control() {
            continue;
        }
        if space {
            title.push(' ');
            count += 1;
            space = false;
        }
        if count == MAX_TITLE_CHARS {
            break;
        }
        title.push(ch);
        count += 1;
        if count == MAX_TITLE_CHARS {
            break;
        }
    }
    (!title.is_empty()).then_some(title)
}

#[derive(Debug)]
enum Fault {
    BadRequest,
    Forbidden,
    OwnerChanged,
    Unavailable,
}

impl Fault {
    fn response(self) -> Response {
        let (status, error) = match self {
            Self::BadRequest => (StatusCode::BAD_REQUEST, "bad_request"),
            Self::Forbidden => (StatusCode::FORBIDDEN, "forbidden"),
            Self::OwnerChanged => (StatusCode::FORBIDDEN, "title_owner_changed"),
            Self::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "title_policy_unavailable"),
        };
        reply(status, json!({"error":error}))
    }
}

pub(super) async fn put(
    State(state): State<ServerState>,
    RoutePath(device): RoutePath<String>,
    request: Request,
) -> Response {
    let credential = {
        let latest = state.latest.borrow();
        if !authorized(request.headers(), &latest.secret) {
            return unauthorized();
        }
        Arc::clone(&latest.secret)
    };
    if !uploads::valid_device(&device) {
        return Fault::BadRequest.response();
    }
    let Ok(body) =
        tokio::time::timeout(BODY_TIMEOUT, to_bytes(request.into_body(), BODY_BYTES)).await
    else {
        return reply(StatusCode::REQUEST_TIMEOUT, json!({"error":"body_timeout"}));
    };
    let Ok(body) = body else {
        return reply(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({"error":"payload_too_large"}),
        );
    };
    let claim = match serde_json::from_slice(&body)
        .map_err(|_| Fault::BadRequest)
        .and_then(parse)
    {
        Ok(claim) => claim,
        Err(error) => return error.response(),
    };
    tokio::task::spawn_blocking(move || {
        let mut response = unauthorized();
        state.change(|latest, uploads| {
            if !Arc::ptr_eq(&latest.secret, &credential) {
                return false;
            }
            let (policy, changed) = match latest.titles.update(&device, claim) {
                Ok(result) => result,
                Err(error) => {
                    response = error.response();
                    return false;
                }
            };
            let mut value =
                json!({"ok":true,"enabled":policy.enabled,"generation":policy.generation});
            if let Some(owner) = policy.owner {
                value["owner"] = owner.into();
            }
            let recovered = match latest.recover_ranges(uploads) {
                Ok(recovered) => recovered,
                Err(_) => {
                    response = reply(
                        StatusCode::SERVICE_UNAVAILABLE,
                        json!({"error":"fixed_range_storage_unavailable"}),
                    );
                    return changed;
                }
            };
            response = reply(StatusCode::OK, value);
            let saved = if changed {
                let saved = uploads.invalidate_titles(&device);
                latest.refresh(Local::now().date_naive(), Utc::now(), uploads);
                saved
            } else {
                uploads.retry_range_flush()
            };
            if saved.is_err() {
                response = reply(
                    StatusCode::SERVICE_UNAVAILABLE,
                    json!({"error":"fixed_range_storage_unavailable"}),
                );
            }
            changed || recovered
        });
        response
    })
    .await
    .unwrap_or_else(|_| Fault::Unavailable.response())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICE: &str = "fixture-desktop";
    const FIRST: &str = "00000000-0000-4000-8000-000000000001";
    const SECOND: &str = "00000000-0000-4000-8000-000000000002";

    fn change(store: &mut Store, enabled: bool, owner: &str, claim: bool) -> (Policy, bool) {
        let mut body = json!({"enabled":enabled,"owner":owner});
        if claim {
            body["claim"] = true.into();
        }
        store.update(DEVICE, parse(body).unwrap()).unwrap()
    }

    #[test]
    fn title_sharing_requires_a_valid_matching_generation_and_survives_a_restart() {
        let root = tempfile::tempdir().unwrap();
        let mut store = Store::open(Some(root.path()), true);
        assert!(!store.permits(DEVICE, Some(0)));
        let (joined, changed) = change(&mut store, true, FIRST, true);
        assert!(changed);
        assert_eq!(joined.generation, 1);
        assert!(store.permits(DEVICE, Some(1)));
        assert!(!store.permits(DEVICE, None));
        assert!(Store::open(Some(root.path()), true).permits(DEVICE, Some(1)));

        assert!(!Store::open(Some(root.path()), false).permits(DEVICE, Some(1)));
        let mut resumed = Store::open(Some(root.path()), true);
        assert!(!resumed.permits(DEVICE, Some(1)));
        assert_eq!(change(&mut resumed, true, FIRST, false).0.generation, 3);
        resumed.retire(DEVICE).unwrap();
        let mut rejoined = Store::open(Some(root.path()), true);
        assert_eq!(change(&mut rejoined, true, FIRST, false).0.generation, 5);
        assert!(!rejoined.permits(DEVICE, Some(3)));

        // The Settings switch behaves like a restart without title sharing.
        rejoined.accept(false);
        assert!(!rejoined.permits(DEVICE, Some(5)));
        rejoined.accept(true);
        assert!(!rejoined.permits(DEVICE, Some(5)));
        assert_eq!(change(&mut rejoined, true, FIRST, false).0.generation, 7);
    }

    #[test]
    fn old_owner_cannot_take_over_or_revoke_a_new_claim() {
        let root = tempfile::tempdir().unwrap();
        let mut store = Store::open(Some(root.path()), true);
        change(&mut store, true, FIRST, true);
        let invalid = parse(json!({"enabled":true,"owner":SECOND})).unwrap();
        assert!(matches!(
            store.update(DEVICE, invalid),
            Err(Fault::OwnerChanged)
        ));
        let (joined, changed) = change(&mut store, true, SECOND, true);
        assert!(changed);
        assert_eq!(joined.generation, 2);

        let (status, changed) = change(&mut store, false, FIRST, false);
        assert!(!changed);
        assert_eq!(status.owner, None);
        assert!(store.permits(DEVICE, Some(2)));
        let (status, changed) = change(&mut store, false, SECOND, false);
        assert!(changed);
        assert!(!status.enabled);
        assert_eq!(status.generation, 3);
        assert!(!store.permits(DEVICE, Some(2)));
    }

    #[test]
    fn retirement_cannot_succeed_when_the_saved_policy_is_unreadable() {
        let root = tempfile::tempdir().unwrap();
        let mut first = Store::open(Some(root.path()), true);
        let generation = change(&mut first, true, FIRST, true).0.generation;

        let policy_file = root.path().join(FILE);
        let backup = root.path().join("fixture-backup.json");
        std::fs::rename(&policy_file, &backup).unwrap();
        std::fs::create_dir(&policy_file).unwrap();
        let mut unreadable = Store::open(Some(root.path()), true);
        assert!(!unreadable.enabled());
        assert!(unreadable.retire(DEVICE).is_err());

        std::fs::remove_dir(&policy_file).unwrap();
        std::fs::rename(&backup, &policy_file).unwrap();
        let mut recovered = Store::open(Some(root.path()), true);
        assert!(recovered.permits(DEVICE, Some(generation)));
        recovered.retire(DEVICE).unwrap();
        assert!(!Store::open(Some(root.path()), true).permits(DEVICE, Some(generation)));
    }

    #[test]
    fn persistence_failure_does_not_report_a_successful_revocation() {
        let root = tempfile::tempdir().unwrap();
        let mut store = Store::open(Some(root.path()), true);
        change(&mut store, true, FIRST, true);
        let blocker = root.path().join("unavailable");
        std::fs::write(&blocker, b"generated fixture").unwrap();
        store.path = Some(blocker.join(FILE));
        let request = parse(json!({"enabled":false,"owner":FIRST})).unwrap();
        assert!(matches!(
            store.update(DEVICE, request),
            Err(Fault::Unavailable)
        ));
        assert!(store.permits(DEVICE, Some(1)));
    }

    #[test]
    fn title_requests_and_display_text_have_strict_shapes() {
        for invalid in [
            json!({"enabled":"true"}),
            json!({"enabled":true,"owner":null}),
            json!({"enabled":true,"claim":false}),
            json!({"enabled":false,"claim":true,"owner":FIRST}),
            json!({"enabled":true,"owner":"00000000-0000-4000-8000-00000000000A"}),
            json!({"enabled":false,"unexpected":"fixture"}),
        ] {
            assert!(matches!(parse(invalid), Err(Fault::BadRequest)));
        }
        assert_eq!(claimed_generation(&json!(7)), Some(7));
        assert_eq!(claimed_generation(&json!(7.0)), Some(7));
        assert_eq!(claimed_generation(&json!("7")), None);
        assert_eq!(claimed_generation(&json!(7.1)), None);
        assert_eq!(claimed_generation(&json!(MAX_GENERATION + 1)), None);
        assert_eq!(
            canonical_title(&json!(" \tGenerated\n title ")).as_deref(),
            Some("Generated title")
        );
        assert_eq!(
            canonical_title(&json!("🧪".repeat(170)))
                .unwrap()
                .chars()
                .count(),
            MAX_TITLE_CHARS
        );
    }
}
