//! Finds the models of the scores in the user's own usage.

use super::Model;
use crate::usage::ModelTotal;
use std::collections::HashMap;

const FAMILIES: [&str; 4] = ["haiku", "sonnet", "opus", "fable"];

/// The part of a usage that belongs to models with scores.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Profile {
    /// The tokens of each model, by its ID.
    totals: HashMap<String, u64>,
    pub input: u128,
    pub output: u128,
    pub read: u128,
    pub write: u128,
    /// Tokens of an unknown kind.
    pub unknown: u128,
}

impl Profile {
    pub(crate) fn new(models: &[Model], usage: &[ModelTotal]) -> Self {
        let ids = ids(models);
        let mut profile = Self::default();
        for row in usage.iter().filter(|row| row.tokens > 0) {
            let Some(Some(id)) = ids.get(&alias(&row.name)) else {
                continue;
            };
            let total = profile.totals.entry((*id).to_owned()).or_default();
            *total = total.saturating_add(row.tokens);
            let tokens = u128::from(row.tokens);
            let part = |part: Option<u64>| u128::from(part.unwrap_or(0));
            let [read, write] = [row.cache_read, row.cache_write].map(part);
            let [output, unknown] = [row.output, row.unclassified].map(part);
            // Parts that are larger than their total say nothing about the kinds.
            let Some(input) = tokens.checked_sub(read + write + output + unknown) else {
                profile.unknown += tokens;
                continue;
            };
            if row.output.is_some() {
                profile.input += input;
                profile.output += output;
            } else {
                profile.unknown += input;
            }
            profile.read += read;
            profile.write += write;
            profile.unknown += unknown;
        }
        profile
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.totals.is_empty()
    }

    pub(crate) fn tokens(&self, model: &Model) -> Option<u64> {
        self.totals.get(&model.id).copied()
    }

    pub(crate) fn total(&self) -> u128 {
        self.totals.values().copied().map(u128::from).sum()
    }

    /// What the same usage would cost with another model, in USD. Tokens of an unknown kind cost
    /// the mixed price, and a missing cache price is that of the input.
    pub(crate) fn cost(&self, model: &Model) -> f64 {
        (self.input as f64 * model.input
            + self.output as f64 * model.output
            + self.read as f64 * model.cache_read.unwrap_or(model.input)
            + self.write as f64 * model.cache_write.unwrap_or(model.input)
            + self.unknown as f64 * model.price())
            / 1e6
    }
}

/// The IDs of the models by every name they go by. A name that fits two models has none.
fn ids(models: &[Model]) -> HashMap<String, Option<&str>> {
    let mut ids = HashMap::new();
    let mut register = |name: String, id| {
        ids.entry(name)
            .and_modify(|known| {
                if *known != Some(id) {
                    *known = None;
                }
            })
            .or_insert(Some(id));
    };
    for model in models {
        let last = |path: &str| path.rsplit('/').next().unwrap_or_default().to_owned();
        let (id, slug) = (last(&model.id), last(&model.slug));
        for name in [&model.id, &model.slug, &model.name, &id, &slug] {
            if name.is_empty() {
                continue;
            }
            let name = alias(name);
            if let Some(swapped) = swapped(&name) {
                register(swapped, &*model.id);
            }
            register(name, &model.id);
        }
    }
    ids
}

/// The name of a model without its route, region and variant.
fn alias(name: &str) -> String {
    let name = name.trim().to_lowercase();
    let mut name = name.as_str();
    let routes = [
        "openrouter/",
        "models/",
        "vertex_ai/",
        "vertex/",
        "bedrock/",
    ];
    if let Some(rest) = routes.iter().find_map(|route| name.strip_prefix(route)) {
        name = rest;
    }
    let regions = ["global.", "us.", "eu.", "apac.", "au.", "jp."];
    let region = regions.iter().find_map(|region| name.strip_prefix(region));
    let vendors = [
        "anthropic.",
        "amazon.",
        "cohere.",
        "deepseek.",
        "meta.",
        "mistral.",
    ];
    let bare = region.unwrap_or(name);
    if let Some(rest) = vendors.iter().find_map(|vendor| bare.strip_prefix(vendor)) {
        name = rest;
    }
    name = without_version(name);
    let variants = [":free", ":nitro", ":floor", ":online", ":exacto"];
    if let Some(rest) = variants.iter().find_map(|end| name.strip_suffix(end)) {
        name = rest;
    }
    name = name.strip_suffix("[1m]").unwrap_or(name);
    let bytes = name.as_bytes();
    let digit = |index: usize| bytes.get(index).is_some_and(u8::is_ascii_digit);
    name.char_indices()
        .map(|(index, letter)| {
            let between = letter == '.' && index > 0 && digit(index - 1) && digit(index + 1);
            if between { '-' } else { letter }
        })
        .collect()
}

/// Removes an end like `-v1:0`.
fn without_version(name: &str) -> &str {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let version = name.rsplit_once("-v").filter(|(_, version)| {
        let parts = version.split_once(':');
        parts.is_some_and(|(major, minor)| digits(major) && digits(minor))
    });
    version.map_or(name, |(name, _)| name)
}

/// `claude-4-5-opus` as `claude-opus-4-5`, which is how usage names it.
fn swapped(name: &str) -> Option<String> {
    let parts: Vec<_> = name.strip_prefix("claude-")?.split('-').collect();
    let number = |part: &&str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    let family = parts.iter().position(|part| !number(part))?;
    let (version, rest) = parts.split_at(family);
    let dated = match rest[1..] {
        [] => true,
        [date] => date.len() == 8 && number(&date),
        _ => false,
    };
    (family > 0 && FAMILIES.contains(&rest[0]) && dated).then(|| {
        let mut name = format!("claude-{}-{}", rest[0], version.join("-"));
        for date in &rest[1..] {
            name = format!("{name}-{date}");
        }
        name
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_plugins::model_intelligence::tests::models;

    fn row(name: &str, tokens: u64, parts: [Option<u64>; 4]) -> ModelTotal {
        let [output, cache_read, cache_write, unclassified] = parts;
        ModelTotal {
            name: name.into(),
            tokens,
            output,
            cache_read,
            cache_write,
            unclassified,
        }
    }

    #[test]
    fn names_lose_their_route_region_and_variant() {
        for (name, expected) in [
            (" OpenRouter/OpenAI/GPT-6.2:free ", "openai/gpt-6-2"),
            ("us.anthropic.claude-opus-7-v1:0", "claude-opus-7"),
            ("bedrock/anthropic.claude-opus-7", "claude-opus-7"),
            ("us.other.model", "us.other.model"),
            ("claude-opus-7[1m]", "claude-opus-7"),
            ("gpt-6.2.1", "gpt-6-2-1"),
            ("model-v2", "model-v2"),
            ("model.v2:nitro", "model.v2"),
        ] {
            assert_eq!(alias(name), expected);
        }
        assert_eq!(swapped("claude-4-5-opus").unwrap(), "claude-opus-4-5");
        let dated = swapped("claude-4-sonnet-20260514").unwrap();
        assert_eq!(dated, "claude-sonnet-4-20260514");
        for other in ["claude-opus-4", "claude-4", "claude-4-opus-fast", "gpt-4"] {
            assert!(swapped(other).is_none(), "{other}");
        }
    }

    #[test]
    fn a_name_of_two_models_belongs_to_none() {
        let mut models = models();
        models[1].name = models[0].name.clone();
        let name = models[0].name.clone();
        let usage = [row(&name, 10, [Some(1), None, None, None])];
        assert!(Profile::new(&models, &usage).is_empty());
        let usage = [row(&models[0].id, 10, [Some(1), None, None, None])];
        assert_eq!(Profile::new(&models, &usage).tokens(&models[0]), Some(10));
    }

    #[test]
    fn kinds_that_are_not_known_stay_unknown() {
        let models = models();
        let id = &models[0].id;
        let usage = [
            row(id, 100, [Some(10), Some(50), Some(5), None]),
            row(id, 100, [None, Some(40), None, None]),
            row(id, 100, [Some(80), Some(40), None, None]),
            row(id, 100, [Some(10), None, None, Some(70)]),
            row(id, 0, [None; 4]),
            row("something else", 1_000, [Some(1), None, None, None]),
        ];
        let profile = Profile::new(&models, &usage);
        assert_eq!(profile.tokens(&models[0]), Some(400));
        assert_eq!(profile.total(), 400);
        let parts = [
            profile.input,
            profile.output,
            profile.read,
            profile.write,
            profile.unknown,
        ];
        assert_eq!(parts, [35 + 20, 20, 90, 5, 60 + 100 + 70]);
        assert_eq!(parts.iter().sum::<u128>(), 400);
    }

    #[test]
    fn the_cost_uses_the_input_price_for_a_missing_cache_price() {
        let mut model = models()[0].clone();
        (model.input, model.output) = (4.0, 20.0);
        (model.cache_read, model.cache_write) = (Some(0.5), None);
        let million = 1_000_000;
        let profile = Profile {
            input: million,
            output: million,
            read: million,
            write: million,
            unknown: million,
            ..Profile::default()
        };
        assert_eq!(profile.cost(&model), 4.0 + 20.0 + 0.5 + 4.0 + 8.0);
    }
}
