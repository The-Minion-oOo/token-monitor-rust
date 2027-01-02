//! What a device on a Hub used in a period or on a day, by tool and model with the costs, as the
//! app knows it of its own computer.

use super::DeviceAccounting;
use super::devices::{clean, cost, count, field};
use crate::scanner_report::{Counters, Timing, canonical_model_label};
use crate::usage::{ModelReport, ModelUsage, Tokens, Tool, Unsorted};
use serde_json::Value;
use std::collections::BTreeMap;

type Models = BTreeMap<String, ModelUsage>;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct DeviceReport {
    pub tools: BTreeMap<Tool, ModelUsage>,
    pub models: BTreeMap<Tool, Models>,
    pub unsorted: Unsorted,
    pub timing: Option<Counters>,
    /// The same for each model. Older devices don't send it.
    pub model_timing: BTreeMap<String, Counters>,
    pub price: (f64, u128),
    pub components: Tokens,
}

// A cost is always a number here.
impl Eq for DeviceReport {}

/// The names of the kinds of tokens and of the prices in one place of the wire.
struct Parts<'a> {
    tokens: u64,
    output: &'a Value,
    cache_read: &'a Value,
    cache_write: &'a Value,
    cost: &'a Value,
    unpriced: &'a Value,
}

impl Parts<'_> {
    /// The usage, with no more of a kind than there is in total.
    fn usage(&self) -> ModelUsage {
        let mut left = self.tokens;
        let mut part = |value: &Value| {
            let part = count(value).unwrap_or(0).min(left);
            left -= part;
            part
        };
        let tokens = Tokens {
            cache_read: part(self.cache_read),
            cache_write: part(self.cache_write),
            output: part(self.output),
            reasoning: 0,
            input: left,
        };
        let usd = cost(self.cost);
        let unpriced = match usd {
            // Older versions leave the cost out when it is zero.
            None => count(self.unpriced).unwrap_or(self.tokens),
            Some(_) => count(self.unpriced).unwrap_or(0),
        };
        ModelUsage {
            tokens,
            cost_usd: usd.unwrap_or(0.0),
            unpriced_tokens: unpriced.min(self.tokens),
        }
    }
}

pub(super) fn tool(id: &str) -> Option<Tool> {
    let id = match id {
        "antigravity-cli" => "antigravity",
        id => id,
    };
    Tool::ALL.into_iter().find(|tool| tool.id() == id)
}

fn entries(value: &Value) -> impl Iterator<Item = (&String, &Value)> {
    value.as_object().into_iter().flatten()
}

fn sum(rows: impl Iterator<Item = ModelUsage>) -> Option<ModelUsage> {
    let mut total = ModelUsage::default();
    for row in rows {
        total.add(row).ok()?;
    }
    Some(total)
}

fn timing(row: &Value, usage: Tokens) -> Option<Counters> {
    if row["capabilities"]["throughput"] == false {
        return None;
    }
    let timed = count(field(row, "timedTokens", "timed_tokens"))?;
    let output = count(field(row, "timedOutputTokens", "timed_output_tokens"))?;
    let duration = count(field(row, "timedDurationMs", "timed_duration_ms"))?;
    (timed <= usage.total() && output <= timed && output <= usage.output && duration > 0).then_some(
        Counters {
            timed_tokens: u128::from(timed),
            timed_output_tokens: u128::from(output),
            total_duration_ms: u128::from(duration),
        },
    )
}

/// Adds usage. What can't be added is left out, because no real total is that large.
fn add(rows: &mut Models, name: &str, usage: ModelUsage) {
    if usage != ModelUsage::default() {
        let _ = rows.entry(name.to_owned()).or_default().add(usage);
    }
}

impl DeviceReport {
    #[cfg(desktop)]
    pub(crate) fn into_model_report(mut self, day: chrono::NaiveDate) -> ModelReport {
        self.unsorted.reported_price = Some(self.price);
        ModelReport {
            day,
            tools: self.tools,
            models: self.models,
            timing: self.timing.map(|all| Timing {
                all,
                models: self.model_timing,
            }),
            unsorted: self.unsorted,
        }
    }

    /// Today, this month or all time.
    pub(crate) fn period(period: &Value) -> Option<Self> {
        let tokens = count(field(period, "totalTokens", "total_tokens"))?;
        let usd = field(period, "costUsd", "cost_usd");
        let usd = if cost(usd).is_some() {
            usd
        } else {
            &period["cost"]
        };
        let total = Parts {
            tokens,
            output: field(period, "outputTokens", "output_tokens"),
            cache_read: field(period, "cacheReadTokens", "cache_read_tokens"),
            cache_write: field(period, "cacheWriteTokens", "cache_write_tokens"),
            cost: usd,
            unpriced: field(period, "unpricedTokens", "unpriced_tokens"),
        }
        .usage();
        let tools = entries(&period["clients"]).filter_map(|(id, tokens)| {
            let part = |map: &str| &period[map][id];
            let usage = Parts {
                tokens: count(tokens)?,
                output: part("clientOutputs"),
                cache_read: part("clientCacheReads"),
                cache_write: part("clientCacheWrites"),
                cost: part("clientCosts"),
                unpriced: part("clientUnpricedTokens"),
            };
            Some((tool(id)?, usage.usage()))
        });
        let mut report = Self::new(total, tools);
        report.timing = timing(period, total.tokens);
        for (name, row) in entries(&period["modelThroughput"]) {
            let part = |key: &str| count(&row[key]).map(u128::from);
            let counters = || {
                Some(Counters {
                    timed_tokens: part("timedTokens")?,
                    timed_output_tokens: part("timedOutputTokens")?,
                    total_duration_ms: part("timedDurationMs")?,
                })
            };
            if let (Some(name), Some(counters)) = (clean(name, 96), counters()) {
                let name = canonical_model_label(&name).into_owned();
                report.model_timing.insert(name, counters);
            }
        }
        // The kinds of tokens are known for each model, but not for each tool that used it.
        let mut kinds: BTreeMap<&str, Tokens> = entries(&period["models"])
            .filter_map(|(name, tokens)| {
                let part = |map: &str| &period[map][name];
                let parts = Parts {
                    tokens: count(tokens)?,
                    output: part("modelOutputs"),
                    cache_read: part("modelCacheReads"),
                    cache_write: part("modelCacheWrites"),
                    cost: &Value::Null,
                    unpriced: &Value::Null,
                };
                Some((name.as_str(), parts.usage().tokens))
            })
            .collect();
        for (id, rows) in entries(&period["clientModels"]) {
            let Some((tool, known)) =
                tool(id).and_then(|tool| Some((tool, report.tools.get(&tool)?)))
            else {
                continue;
            };
            let mut models = Models::new();
            for (name, tokens) in entries(rows) {
                let (Some(label), Some(tokens)) = (clean(name, 120), count(tokens)) else {
                    continue;
                };
                let mut usage = Parts {
                    tokens,
                    output: &Value::Null,
                    cache_read: &Value::Null,
                    cache_write: &Value::Null,
                    cost: &period["clientModelCosts"][id][name],
                    unpriced: &period["clientModelUnpricedTokens"][id][name],
                }
                .usage();
                if let Some(kinds) = kinds.get_mut(name.as_str()) {
                    usage.tokens = take(kinds, tokens);
                }
                add(&mut models, tool.shared_model(&label).as_ref(), usage);
            }
            let fits = sum(models.values().copied())
                .is_some_and(|sum| sum.tokens.total() <= known.tokens.total());
            if fits && !models.is_empty() {
                report.models.insert(tool, models);
            }
        }
        if report.models.is_empty() {
            let models = entries(&period["models"]).map(|(name, tokens)| {
                let part = |map: &str| &period[map][name];
                (
                    name,
                    Parts {
                        tokens: count(tokens).unwrap_or(0),
                        output: part("modelOutputs"),
                        cache_read: part("modelCacheReads"),
                        cache_write: part("modelCacheWrites"),
                        cost: part("modelCosts"),
                        unpriced: part("modelUnpricedTokens"),
                    },
                )
            });
            report.unsorted.models = loose(total, report.sole_tool(total.tokens.total()), models);
        }
        Some(report)
    }

    /// A day of a history.
    pub(crate) fn day(day: &Value) -> Option<Self> {
        fn parts(row: &Value) -> Option<Parts<'_>> {
            Some(Parts {
                tokens: count(row).or_else(|| count(&row["tokens"]))?,
                output: &row["outputTokens"],
                cache_read: &row["cacheReadTokens"],
                cache_write: &row["cacheWriteTokens"],
                cost: field(row, "cost", "costUsd"),
                unpriced: &row["unpricedTokens"],
            })
        }
        let total = parts(day)?.usage();
        let tools = entries(&day["perClient"])
            .filter_map(|(id, row)| Some((tool(id)?, parts(row)?.usage())));
        let mut report = Self::new(total, tools);
        report.timing = timing(day, total.tokens);
        let models = entries(&day["perModel"]).filter_map(|(name, row)| Some((name, parts(row)?)));
        let owner = report.sole_tool(total.tokens.total());
        let models = loose(total, owner, models);
        if let Some(tool) = owner {
            if !models.is_empty() {
                report.models.insert(tool, models);
            }
        } else {
            report.unsorted.models = models;
        }
        Some(report)
    }

    fn sole_tool(&self, total: u64) -> Option<Tool> {
        self.tools
            .iter()
            .find_map(|(&tool, row)| (total > 0 && row.tokens.total() == total).then_some(tool))
    }

    fn new(total: ModelUsage, tools: impl Iterator<Item = (Tool, ModelUsage)>) -> Self {
        let mut report = Self {
            price: (total.cost_usd, total.unpriced_tokens.into()),
            components: total.tokens,
            ..Self::default()
        };
        let mut whole = true;
        for (tool, usage) in tools {
            whole &= report.tools.entry(tool).or_default().add(usage).is_ok();
        }
        let known = sum(report.tools.values().copied())
            .filter(|known| whole && known.tokens.total() <= total.tokens.total());
        let Some(known) = known else {
            // They can't be right, and the total can.
            report.tools.clear();
            report.unsorted.rest = total;
            return report;
        };
        let tokens = total.tokens.total() - known.tokens.total();
        let unpriced = total.unpriced_tokens.saturating_sub(known.unpriced_tokens);
        let mut kinds = Tokens {
            input: total.tokens.input.saturating_sub(known.tokens.input),
            output: total.tokens.output.saturating_sub(known.tokens.output),
            cache_read: (total.tokens.cache_read).saturating_sub(known.tokens.cache_read),
            cache_write: (total.tokens.cache_write).saturating_sub(known.tokens.cache_write),
            reasoning: 0,
        };
        // Sums of the same costs in another order differ after many decimals.
        let usd = ((total.cost_usd - known.cost_usd) * 1e6).round() / 1e6;
        report.unsorted.rest = ModelUsage {
            tokens: take(&mut kinds, tokens),
            cost_usd: usd.max(0.0),
            unpriced_tokens: unpriced.min(tokens),
        };
        report
    }

    /// What is known when the models of a day are missing.
    pub(crate) fn without_models(usage: &DeviceAccounting) -> Self {
        let kind = |tokens: Option<u64>| tokens.map_or(Value::Null, Value::from);
        let mut total = Parts {
            tokens: usage.tokens,
            output: &kind(usage.output),
            cache_read: &kind(usage.cache_read),
            cache_write: &kind(usage.cache_write),
            cost: &(usage.cost_usd.clone()).map_or(Value::Null, Value::Number),
            unpriced: &kind(usage.unpriced_tokens),
        }
        .usage();
        let mut report = Self {
            price: (total.cost_usd, total.unpriced_tokens.into()),
            components: total.tokens,
            ..Self::default()
        };
        // The cost is known for all tools together. It stays with the rest.
        for (tool, &tokens) in Tool::ALL
            .into_iter()
            .zip(usage.clients.iter().flat_map(|all| &**all))
        {
            if tokens == 0 {
                continue;
            }
            total.unpriced_tokens = total.unpriced_tokens.saturating_sub(tokens);
            let row = ModelUsage {
                tokens: take(&mut total.tokens, tokens),
                cost_usd: 0.0,
                unpriced_tokens: tokens,
            };
            report.tools.insert(tool, row);
        }
        report.unsorted.rest = total;
        report
    }

    pub(crate) fn tokens(&self) -> u64 {
        let tools = self.tools.values().map(|row| row.tokens.total());
        tools.fold(self.unsorted.rest.tokens.total(), u64::saturating_add)
    }

    /// Adds another day or device.
    pub(crate) fn add(&mut self, other: &Self) {
        self.price.0 += other.price.0;
        self.price.1 += other.price.1;
        let _ = self.components.add(other.components);
        for (&tool, &usage) in &other.tools {
            let _ = self.tools.entry(tool).or_default().add(usage);
        }
        for (&tool, rows) in &other.models {
            let models = self.models.entry(tool).or_default();
            rows.iter()
                .for_each(|(name, usage)| add(models, name, *usage));
        }
        for (name, usage) in &other.unsorted.models {
            add(&mut self.unsorted.models, name, *usage);
        }
        let _ = self.unsorted.rest.add(other.unsorted.rest);
        if let Some(timing) = other.timing {
            self.timing.get_or_insert_default().add(timing);
        }
    }

    /// Adds the usage of this computer.
    pub(crate) fn add_own(&mut self, own: &ModelReport) {
        let mut components = own.unsorted.rest.tokens;
        for row in own.tools.values() {
            let _ = components.add(row.tokens);
        }
        self.add(&Self {
            tools: own.tools.clone(),
            models: own.models.clone(),
            unsorted: own.unsorted.clone(),
            timing: own.timing.as_ref().map(|timing| timing.all),
            model_timing: BTreeMap::new(),
            price: own.pricing_totals(),
            components,
        });
    }
}

/// Takes `tokens` out of what is known of the kinds. The input fills up what is missing.
fn take(kinds: &mut Tokens, tokens: u64) -> Tokens {
    let mut left = tokens;
    let mut part = |kind: &mut u64| {
        let part = (*kind).min(left);
        *kind -= part;
        left -= part;
        part
    };
    let cache_read = part(&mut kinds.cache_read);
    let cache_write = part(&mut kinds.cache_write);
    let output = part(&mut kinds.output);
    part(&mut kinds.input);
    Tokens {
        input: tokens - cache_read - cache_write - output,
        output,
        cache_read,
        cache_write,
        reasoning: 0,
    }
}

/// Models without their tool, or none when they are more than the total.
fn loose<'a>(
    total: ModelUsage,
    owner: Option<Tool>,
    rows: impl Iterator<Item = (&'a String, Parts<'a>)>,
) -> Models {
    let mut models = Models::new();
    for (name, parts) in rows {
        if let Some(name) = clean(name, 120) {
            let label = owner.map_or_else(
                || canonical_model_label(&name),
                |tool| tool.shared_model(&name),
            );
            add(&mut models, label.as_ref(), parts.usage());
        }
    }
    let fits =
        sum(models.values().copied()).is_some_and(|sum| sum.tokens.total() <= total.tokens.total());
    if fits { models } else { Models::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_period_keeps_every_token_and_cost_of_a_device() {
        let period = json!({
            "totalTokens": 1000, "outputTokens": 100, "cacheReadTokens": 300, "costUsd": 2.0,
            "unpricedTokens": 50,
            "clients": {"codex": 600, "claude": 300, "newtool": 100},
            "clientCosts": {"codex": 1.5, "claude": 0.25}, "clientOutputs": {"codex": 80},
            "clientUnpricedTokens": {"claude": 50},
            "models": {"gpt-test": 600, "claude-test": 300},
            "modelOutputs": {"gpt-test": 80},
            "clientModels": {"codex": {"gpt-test": 600}, "claude": {"claude-test": 300}},
            "clientModelCosts": {"codex": {"gpt-test": 1.5}, "claude": {"claude-test": 0.25}},
            "clientModelUnpricedTokens": {"claude": {"claude-test": 50}},
        });
        let report = DeviceReport::period(&period).unwrap();
        assert_eq!(report.tokens(), 1000);
        let codex = report.tools[&Tool::Codex];
        assert_eq!(
            (codex.tokens.total(), codex.tokens.output, codex.cost_usd),
            (600, 80, 1.5)
        );
        assert_eq!(report.models[&Tool::Codex]["gpt-test"], codex);
        assert_eq!(
            report.models[&Tool::Claude]["claude-test"].unpriced_tokens,
            50
        );
        let rest = report.unsorted.rest;
        assert_eq!(
            (rest.tokens.total(), rest.cost_usd, rest.unpriced_tokens),
            (100, 0.25, 0)
        );
        assert!(report.unsorted.models.is_empty());

        // Tools that have more than the total can't be right.
        let mut wrong = period.clone();
        wrong["clients"]["codex"] = 5000.into();
        let report = DeviceReport::period(&wrong).unwrap();
        assert_eq!((report.tokens(), report.tools.len()), (1000, 0));
        assert_eq!(report.unsorted.rest.cost_usd, 2.0);
        // An older version sends only the total.
        let report = DeviceReport::period(&json!({"totalTokens": 7})).unwrap();
        assert_eq!(
            (report.tokens(), report.unsorted.rest.unpriced_tokens),
            (7, 7)
        );
        assert!(DeviceReport::period(&json!({})).is_none());
    }

    #[test]
    fn a_day_names_its_tools_and_its_models() {
        let mut day = json!({
            "date": "2026-12-20", "tokens": 90, "cost": 0.9,
            "perClient": {"codex": {"tokens": 60, "cost": 0.6}, "claude": {"tokens": 30, "cost": 0.3}},
            "perModel": {"gpt-test": {"tokens": 60, "cost": 0.6}, "claude-test": {"tokens": 30, "cost": 0.3}},
        });
        let both = DeviceReport::day(&day).unwrap();
        assert!(both.models.is_empty());
        assert_eq!(both.unsorted.models["gpt-test"].cost_usd, 0.6);
        assert_eq!(both.unsorted.rest, ModelUsage::default());
        day["perClient"] = json!({"codex": {"tokens": 90, "cost": 0.9}});
        let one = DeviceReport::day(&day).unwrap();
        assert_eq!(one.models[&Tool::Codex].len(), 2);
        assert!(one.unsorted.models.is_empty());

        let mut sum = both.clone();
        sum.add(&one);
        assert_eq!(sum.tokens(), 180);
        assert_eq!(sum.tools[&Tool::Codex].tokens.total(), 150);

        let known = DeviceAccounting::read_day(&day).unwrap();
        let known = DeviceReport::without_models(&known);
        assert_eq!(
            (known.tokens(), known.tools[&Tool::Codex].tokens.total()),
            (90, 90)
        );
        assert_eq!(known.unsorted.rest.cost_usd, 0.9);
    }
}
