//! Usage of the tools a device no longer tracks. Its uploads leave them out, and the Hub keeps
//! what it had until the device's own day or month ends. All Time stays.

use super::devices::{count, merge_period};
use super::projects::normalized_client;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

const LIMIT: usize = 256;

/// The tools in `trackedClients`, or `None` when the upload doesn't say. A value of another type
/// doesn't say it either.
pub(super) fn read(raw: &Value) -> Option<BTreeSet<String>> {
    let names: Vec<&str> = match raw.get("trackedClients")? {
        Value::Array(names) => names.iter().filter_map(Value::as_str).collect(),
        Value::String(names) => names.split(',').collect(),
        _ => return None,
    };
    let names = names.into_iter().take(LIMIT);
    Some(names.filter_map(normalized_client).collect())
}

/// Adds the tools of `source` that are neither tracked nor in `target`. Returns whether any were.
pub(super) fn keep(
    target: &mut Option<Map<String, Value>>,
    source: &Map<String, Value>,
    tracked: &BTreeSet<String>,
) -> bool {
    let clients = source.get("clients").and_then(Value::as_object);
    let mut kept = false;
    for (client, tokens) in clients.into_iter().flatten() {
        let tokens = count(tokens).unwrap_or(0);
        let name = normalized_client(client);
        let reported = target.as_ref().is_some_and(|target| {
            let clients = target.get("clients").and_then(Value::as_object);
            clients.into_iter().flatten().any(|(other, tokens)| {
                normalized_client(other) == name && count(tokens).unwrap_or(0) > 0
            })
        });
        if tokens == 0 || reported || name.is_none_or(|name| tracked.contains(&name)) {
            continue;
        }
        let mut merged = target.clone().unwrap_or_default();
        if merge_period(&mut merged, &usage(source, client, tokens)).is_some() {
            *target = Some(merged);
            kept = true;
        }
    }
    kept
}

/// The part of `source` that belongs to `client`.
fn usage(source: &Map<String, Value>, client: &str, tokens: u64) -> Map<String, Value> {
    let number = |map: &str| {
        let value = source.get(map).and_then(|map| map.get(client));
        value.and_then(count)
    };
    let split = source
        .get("capabilities")
        .is_some_and(|known| known["tokenComponents"] == true);
    let mut left = tokens;
    let mut part = |value: Option<u64>| {
        let value = value.unwrap_or(0).min(left);
        left -= value;
        value
    };
    let read = part(number("clientCacheReads"));
    let write = part(number("clientCacheWrites"));
    let output = part(number("clientOutputs"));
    // An older upload may not say how the tokens divide.
    let rest = (!split).then_some(u64::MAX);
    let unclassified = part(number("clientUnclassifiedTokens").or(rest));
    let whole = |key: &str| source.get(key).and_then(count);
    let unpriced = number("clientUnpricedTokens").unwrap_or_else(|| {
        if whole("unpricedTokens") == whole("totalTokens") {
            tokens
        } else {
            0
        }
    });
    let one = |value: Value| Value::Object(Map::from_iter([(client.to_owned(), value)]));
    let mut fields = json!({
        "totalTokens": tokens,
        "clients": one(tokens.into()),
        "cacheReadTokens": read,
        "cacheWriteTokens": write,
        "outputTokens": output,
        "unclassifiedTokens": unclassified,
        "unpricedTokens": unpriced.min(tokens),
        "clientCacheReads": one(read.into()),
        "clientCacheWrites": one(write.into()),
        "clientOutputs": one(output.into()),
        "clientUnclassifiedTokens": one(unclassified.into()),
        "clientUnpricedTokens": one(unpriced.min(tokens).into()),
    });
    if source.contains_key("costUsd") {
        let cost = source.get("clientCosts").and_then(|map| map.get(client));
        let cost = cost.cloned().unwrap_or_else(|| json!(0.0));
        fields["costUsd"] = cost.clone();
        fields["clientCosts"] = one(cost);
    }
    let mut split = unclassified == 0;
    for (nested, shared) in [
        ("clientModels", "models"),
        ("clientModelCosts", "modelCosts"),
        ("clientModelUnpricedTokens", "modelUnpricedTokens"),
    ] {
        if let Some(models) = source.get(nested).and_then(|map| map.get(client)) {
            fields[nested] = one(models.clone());
            fields[shared] = models.clone();
        }
    }
    let models = fields["models"].as_object().cloned().unwrap_or_default();
    for (model, tokens) in &models {
        let of = |map: &str| source.get(map).and_then(|map| map.get(model));
        // The parts of a model aren't divided by tool. They are this tool's only when no other
        // tool used the model.
        if of("models") == Some(tokens) {
            for map in [
                "modelCacheReads",
                "modelCacheWrites",
                "modelOutputs",
                "modelUnclassifiedTokens",
            ] {
                if let Some(value) = of(map) {
                    fields[map][model] = value.clone();
                }
            }
        } else {
            fields["modelUnclassifiedTokens"][model] = tokens.clone();
            split = false;
        }
    }
    fields["capabilities"] = json!({"tokenComponents": split, "throughput": false});
    match fields {
        Value::Object(fields) => fields,
        _ => Map::new(),
    }
}
