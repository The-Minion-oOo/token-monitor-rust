use serde_json::{Value, json};

pub(crate) fn identity() -> Value {
    json!({
        "schemaVersion": 1,
        "runtime": "rust-hub",
        "packageVersion": env!("CARGO_PKG_VERSION"),
    })
}

#[cfg(desktop)]
mod comparison;

#[cfg(desktop)]
pub(crate) use comparison::{Build, Condition, Runtime, read};
