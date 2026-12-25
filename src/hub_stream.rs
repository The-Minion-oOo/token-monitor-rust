use chrono::{DateTime, Utc};
use serde_json::{Value, json};

const MAX_REVISION: u64 = (1 << 53) - 1;
const MAX_PATCH_OPS: usize = 4096;

pub struct StreamUpdate {
    pub revision: u64,
    full: String,
    legacy: String,
    incremental: Option<(&'static str, String)>,
}

impl StreamUpdate {
    pub fn new(stats: &Value, at: DateTime<Utc>, previous: Option<(u64, &Value)>) -> Self {
        let base = previous.filter(|(revision, _)| *revision < MAX_REVISION);
        let revision = base.map_or(1, |(revision, _)| revision + 1);
        let mut envelope = json!({"type": "stats", "stats": stats, "at": at});
        let settings_changed = base.is_some_and(|(_, before)| {
            before["syncSettingsRevisions"] != stats["syncSettingsRevisions"]
        });
        let list_changed = base.is_some_and(|(_, before)| {
            before["subscriptionsUpdatedAt"] != stats["subscriptionsUpdatedAt"]
        });
        if list_changed {
            envelope["reason"] = "subscriptions".into();
        } else if settings_changed {
            envelope["reason"] = "sync-settings".into();
        }
        let legacy = envelope.to_string();
        envelope["revision"] = revision.into();
        let full = envelope.to_string();
        // Javis sends everything again after a change to the shared list.
        let incremental = base
            .filter(|_| !list_changed)
            .and_then(|(base_revision, before)| {
                let mut patch = Vec::new();
                diff(before, stats, &mut String::new(), &mut patch);
                if patch.len() > MAX_PATCH_OPS || patch.is_empty() {
                    return None;
                }
                let (event, update) = if is_freshness(&patch) {
                    let device = &stats["devices"][0];
                    let mut clocks = json!({
                        "updatedAt": stats["updatedAt"],
                        "devices": [{
                            "deviceId": device["deviceId"],
                            "updatedAt": device["updatedAt"],
                            "receivedAt": device["receivedAt"],
                        }],
                    });
                    if let Some(at) = stats["limits"].get("updatedAt") {
                        clocks["limits"]["updatedAt"] = at.clone();
                    }
                    ("freshness", json!({"type": "freshness", "stats": clocks}))
                } else {
                    ("delta", json!({"type": "delta", "patch": patch}))
                };
                let mut update = update;
                update["reason"] = if settings_changed {
                    "sync-settings"
                } else {
                    "ingest"
                }
                .into();
                update["baseRevision"] = base_revision.into();
                update["revision"] = revision.into();
                update["at"] = json!(at);
                let update = update.to_string();
                (update.len() + event.len() < full.len() + "stats".len()).then_some((event, update))
            });
        Self {
            revision,
            full,
            legacy,
            incremental,
        }
    }

    pub fn event(&self, v4: bool, previous_revision: Option<u64>) -> (&str, &str) {
        let Some(previous_revision) = previous_revision else {
            return ("snapshot", if v4 { &self.full } else { &self.legacy });
        };
        if !v4 {
            return ("stats", &self.legacy);
        }
        // A slow subscriber can skip a watch value. It needs a complete
        // baseline before it can use the shared incremental frame again.
        if previous_revision.checked_add(1) == Some(self.revision)
            && let Some((event, data)) = &self.incremental
        {
            return (event, data);
        }
        ("stats", &self.full)
    }
}

fn is_freshness(patch: &[Value]) -> bool {
    patch.iter().all(|op| {
        op["op"] == "replace"
            && matches!(
                op["path"].as_str(),
                Some(
                    "/updatedAt"
                        | "/limits/updatedAt"
                        | "/devices/0/updatedAt"
                        | "/devices/0/receivedAt"
                )
            )
    })
}

fn diff(before: &Value, after: &Value, path: &mut String, patch: &mut Vec<Value>) {
    if before == after || patch.len() > MAX_PATCH_OPS {
        return;
    }
    let prefix = path.len();
    match (before, after) {
        (Value::Object(before), Value::Object(after)) => {
            for (key, old) in before {
                push_key(path, key);
                if let Some(new) = after.get(key) {
                    diff(old, new, path, patch);
                } else {
                    patch.push(json!({"op": "remove", "path": path}));
                }
                path.truncate(prefix);
            }
            for (key, value) in after.iter().filter(|(key, _)| !before.contains_key(*key)) {
                push_key(path, key);
                patch.push(json!({"op": "add", "path": path, "value": value}));
                path.truncate(prefix);
            }
        }
        (Value::Array(before), Value::Array(after)) if before.len() == after.len() => {
            for (index, (old, new)) in before.iter().zip(after).enumerate() {
                path.push('/');
                path.push_str(&index.to_string());
                diff(old, new, path, patch);
                path.truncate(prefix);
            }
        }
        _ => patch.push(json!({"op": "replace", "path": path, "value": after})),
    }
}

fn push_key(path: &mut String, key: &str) {
    path.push('/');
    path.push_str(&key.replace('~', "~0").replace('/', "~1"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patches_preserve_removals_nulls_and_escaped_keys() {
        let before = json!({"a/b~": [1, 2], "gone": 10, "keep": "a".repeat(2000)});
        let after = json!({"a/b~": [1, 0], "added": null, "keep": "a".repeat(2000)});
        let update = StreamUpdate::new(&after, Utc::now(), Some((2, &before)));
        let (event, data) = update.event(true, Some(2));
        assert_eq!(event, "delta");
        let data: Value = serde_json::from_str(data).unwrap();
        assert_eq!(data["baseRevision"], 2);
        assert_eq!(data["revision"], 3);
        assert_eq!(data["reason"], "ingest");
        assert_eq!(
            data["patch"],
            json!([
                {"op":"replace","path":"/a~1b~0/1","value":0},
                {"op":"remove","path":"/gone"},
                {"op":"add","path":"/added","value":null},
            ])
        );
        assert_eq!(update.event(true, Some(1)).0, "stats");
        assert_eq!(update.event(true, None).0, "snapshot");
        let legacy: Value = serde_json::from_str(update.event(false, Some(2)).1).unwrap();
        assert!(legacy.get("revision").is_none());
        assert_eq!(legacy["stats"], after);
    }

    #[test]
    fn falls_back_if_the_patch_is_larger_or_revision_wraps() {
        let before = json!({"a": true});
        let after = json!({"a": false});
        let update = StreamUpdate::new(&after, Utc::now(), Some((1, &before)));
        assert_eq!(update.event(true, Some(1)).0, "stats");
        let wrapped = StreamUpdate::new(&after, Utc::now(), Some((MAX_REVISION, &before)));
        assert_eq!(wrapped.revision, 1);
        assert_eq!(wrapped.event(true, Some(MAX_REVISION)).0, "stats");
    }
}
