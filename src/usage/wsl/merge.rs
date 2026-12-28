//! Adds the scanner report for a copied WSL home to the main report.

use crate::scanner_report::{Row, ScannerRow};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, hash_map::Entry};

#[cfg(windows)]
pub(in crate::usage) fn same_report(base: &Value, copy: &Value) -> bool {
    if let Some(windows) = base["windows"].as_object() {
        let Some(other) = copy["windows"].as_object() else {
            return false;
        };
        return base["schemaVersion"] == copy["schemaVersion"]
            && windows.len() == other.len()
            && windows.iter().all(|(name, report)| {
                other
                    .get(name)
                    .is_some_and(|part| same_report(report, part))
            });
    }
    if base["contributions"].is_array() {
        return copy["contributions"].is_array();
    }
    base["entries"].is_array() && copy["entries"].is_array() && base["groupBy"] == copy["groupBy"]
}

fn row_key(row: &Value) -> [Option<String>; 4] {
    ["client", "sessionId", "model", "workspaceKey"]
        .map(|name| row[name].as_str().map(ToOwned::to_owned))
}

/// A row that the report will leave out. Its numbers must not end up in a good one.
fn unreadable(row: &Value) -> bool {
    !ScannerRow::deserialize(row).is_ok_and(|row| row.is_valid())
}

/// Both reports come from the same scanner and arguments, so their fields match.
/// Measured activity time stays with the main report, as it does in Javis.
pub(in crate::usage) fn merge(report: &mut Value, copied: Value) {
    let (Some(report), Value::Object(copied)) = (report.as_object_mut(), copied) else {
        return;
    };
    for (name, value) in copied {
        // The scanner leaves these lists out when they are empty.
        if matches!(name.as_str(), "sessions" | "workspaces") {
            report.entry(name.as_str()).or_insert_with(|| json!([]));
        }
        match (name.as_str(), report.get_mut(&name), value) {
            ("windows", Some(Value::Object(windows)), Value::Object(copied)) => {
                for (name, value) in copied {
                    if let Some(window) = windows.get_mut(&name) {
                        merge(window, value);
                    }
                }
            }
            ("entries", Some(Value::Array(rows)), Value::Array(copied)) => {
                let mut index: HashMap<_, _> = rows
                    .iter()
                    .enumerate()
                    .filter(|(_, row)| !unreadable(row))
                    .map(|(position, row)| (row_key(row), position))
                    .collect();
                for row in copied {
                    // Leave the warning intact for the final reader, without adding bad counts.
                    if unreadable(&row) {
                        rows.push(row);
                        continue;
                    }
                    match index.entry(row_key(&row)) {
                        Entry::Occupied(old) => add(&mut rows[*old.get()], &row),
                        Entry::Vacant(new) => {
                            new.insert(rows.len());
                            rows.push(row);
                        }
                    }
                }
            }
            ("sessions", Some(Value::Array(sessions)), Value::Array(copied)) => {
                sessions.extend(copied);
            }
            ("workspaces", Some(Value::Array(workspaces)), Value::Array(copied)) => {
                for workspace in copied {
                    let key = &workspace["workspaceKey"];
                    if workspaces.iter().all(|old| old["workspaceKey"] != *key) {
                        workspaces.push(workspace);
                    }
                }
            }
            ("contributions", Some(Value::Array(days)), Value::Array(copied)) => {
                add_days(days, copied);
            }
            (name, Some(total), value) if name.starts_with("total") => add(total, &value),
            _ => (),
        }
    }
}

fn add_days(days: &mut Vec<Value>, copied: Vec<Value>) {
    for mut day in copied {
        // Its own measured time would no longer match the main report's total.
        if let Some(day) = day.as_object_mut() {
            day.remove("activeTimeMs");
        }
        match days.iter_mut().find(|old| old["date"] == day["date"]) {
            Some(old) => {
                if let (Some(rows), Value::Array(copied)) =
                    (old["clients"].as_array_mut(), day["clients"].take())
                {
                    rows.extend(copied);
                }
            }
            None => days.push(day),
        }
    }
    days.sort_by(|a, b| a["date"].as_str().cmp(&b["date"].as_str()));
}

fn add(total: &mut Value, value: &Value) {
    match (&mut *total, value) {
        (Value::Object(total), Value::Object(value)) => add_fields(total, value),
        (Value::Number(a), Value::Number(b)) => {
            let sum = match (a.as_i64(), b.as_i64()) {
                (Some(a), Some(b)) => a.checked_add(b).map(Value::from),
                _ => None,
            };
            *total = sum.unwrap_or_else(|| {
                Value::from(a.as_f64().unwrap_or(0.0) + b.as_f64().unwrap_or(0.0))
            });
        }
        (Value::Null, Value::Number(_)) => *total = value.clone(),
        _ => (),
    }
}

fn add_fields(total: &mut Map<String, Value>, value: &Map<String, Value>) {
    for (name, value) in value {
        // These two are rates, not counters.
        if matches!(name.as_str(), "msPer1KTokens" | "tokenCoverage") {
            continue;
        }
        if let Some(total) = total.get_mut(name) {
            add(total, value);
        }
    }
}
