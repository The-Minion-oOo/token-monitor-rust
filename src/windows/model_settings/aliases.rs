use super::{Aliases, valid_alias};
use crate::hub::shared_settings::alias_key;
use crate::usage::{OTHER_MODELS, shared_model_label};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Grouping {
    #[default]
    Off,
    Duplicates,
    Prefix,
}

impl Grouping {
    pub(super) const CHOICES: [(Self, &'static str); 3] = [
        (Self::Off, "Off"),
        (Self::Duplicates, "Group duplicates"),
        (Self::Prefix, "Hide provider prefixes"),
    ];
}

pub(super) fn is_model(raw: &str) -> bool {
    raw != OTHER_MODELS && shared_model_label(raw) == raw
}

fn leaf(id: &str) -> &str {
    id.rsplit('/').find(|part| !part.is_empty()).unwrap_or(id)
}

pub(super) fn resolve(manual: &Aliases, models: &BTreeSet<String>, mode: Grouping) -> Aliases {
    let mut display = manual.clone();
    if mode == Grouping::Off {
        return display;
    }
    let explicit: BTreeMap<_, _> = manual
        .iter()
        .map(|(id, alias)| (alias_key(id), alias.as_str()))
        .collect();
    let leaf_key = |id| alias_key(leaf(id));
    let mut groups = BTreeMap::<String, Vec<&str>>::new();
    for id in models.iter().take(16_384) {
        groups.entry(leaf_key(id)).or_default().push(id);
    }
    for (identity, ids) in groups {
        if ids.len() == 1 && mode == Grouping::Duplicates {
            continue;
        }
        let canonical = ids.iter().copied().min_by_key(|id| {
            let name = leaf(id);
            let lower = name.to_ascii_lowercase();
            (
                name != *id,
                name != lower,
                name.contains(['.', '_', ' ']),
                name.len(),
                lower,
                name,
            )
        });
        let Some(name) = canonical.map(leaf) else {
            continue;
        };
        let inherited = explicit.get(&alias_key(name)).copied().unwrap_or(name);
        for id in ids {
            let label = explicit.get(&alias_key(id)).copied().unwrap_or(inherited);
            if label != id {
                display.insert(id.to_owned(), label.to_owned());
            }
        }
        debug_assert_eq!(alias_key(name), identity);
    }
    display
}

/// The form edits a label for several IDs in one write. Rates keep their individual IDs.
pub(super) fn changes(
    saved: &mut Aliases,
    ids: impl IntoIterator<Item = impl AsRef<str>>,
    alias: &str,
) -> Result<(), &'static str> {
    if !valid_alias(alias) {
        return Err("Use up to 64 characters for the display name.");
    }
    let mut edits = BTreeMap::new();
    for id in ids {
        let id = id.as_ref().trim();
        let key = alias_key(id);
        if !is_model(id) || key == alias_key(alias) {
            return Err("Enter a model ID from the usage report.");
        }
        edits.entry(key).or_insert_with(|| id.to_owned());
    }
    if edits.is_empty() {
        return Err("Enter a model ID from the usage report.");
    }
    saved.retain(|id, _| !edits.contains_key(&alias_key(id)));
    if !alias.is_empty() {
        saved.extend(edits.into_values().map(|id| (id, alias.to_owned())));
    }
    if saved.len() > 4096 {
        return Err("Model aliases must be a map of up to 4,096 entries.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouping_keeps_singletons_and_reseller_suffixes_until_requested() {
        let models = [
            "amazon/claude-opus-4.7",
            "anthropic/claude-opus-4.7-cc",
            "claude-opus-4.7",
            "openai/gpt-5.4",
        ]
        .map(str::to_owned)
        .into_iter()
        .collect();
        let mut manual = Aliases::new();
        changes(&mut manual, ["claude-opus-4.7", "gpt-5.4"], "Daily").unwrap();

        assert_eq!(resolve(&manual, &models, Grouping::Off), manual);
        let duplicates = resolve(&manual, &models, Grouping::Duplicates);
        assert_eq!(duplicates["amazon/claude-opus-4.7"], "Daily");
        assert!(!duplicates.contains_key("openai/gpt-5.4"));
        assert!(!duplicates.contains_key("anthropic/claude-opus-4.7-cc"));
        let prefixes = resolve(&manual, &models, Grouping::Prefix);
        assert_eq!(prefixes["openai/gpt-5.4"], "Daily");
        assert_eq!(
            prefixes["anthropic/claude-opus-4.7-cc"],
            "claude-opus-4.7-cc"
        );

        changes(&mut manual, ["amazon/claude-opus-4.7"], "Cloud").unwrap();
        let explicit = resolve(&manual, &models, Grouping::Prefix);
        assert_eq!(explicit["amazon/claude-opus-4.7"], "Cloud");
        assert_eq!(explicit["claude-opus-4.7"], "Daily");
        changes(&mut manual, ["GPT-5.4"], "").unwrap();
        assert!(!manual.contains_key("gpt-5.4"));
    }
}
