use crate::hub::devices::{cost, count};
use chrono::{Days, NaiveDate};
use serde_json::Value;
use std::collections::BTreeMap;

pub(crate) type TrendDays = BTreeMap<NaiveDate, TrendDay>;
pub(crate) type TrendSeries = BTreeMap<String, TrendAmount>;

pub(crate) fn latest_producer_date(local_day: NaiveDate) -> NaiveDate {
    // At most 26 hours separate civil time zones, so a peer can be two dates ahead.
    local_day
        .checked_add_days(Days::new(2))
        .unwrap_or(local_day)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct TrendAmount {
    pub tokens: u128,
    pub usd: f64,
    pub unpriced: u128,
}

impl TrendAmount {
    pub(super) fn read(row: &Value) -> Option<Self> {
        let tokens = count(&row["tokens"])?;
        let usd = cost(&row["cost"]);
        let unpriced = usd.map_or(tokens, |_| count(&row["unpricedTokens"]).unwrap_or(0));
        Some(Self {
            tokens: tokens.into(),
            usd: usd.unwrap_or_default(),
            unpriced: unpriced.min(tokens).into(),
        })
    }

    pub(crate) fn add(&mut self, other: Self) {
        self.tokens += other.tokens;
        let usd = self.usd + other.usd;
        if usd.is_finite() {
            self.usd = usd;
            self.unpriced += other.unpriced;
        } else {
            self.usd = 0.0;
            self.unpriced = self.tokens;
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct TrendDay {
    pub total: TrendAmount,
    pub tools: TrendSeries,
    pub models: TrendSeries,
}

impl TrendDay {
    fn read(row: &Value) -> Option<Self> {
        let total = TrendAmount::read(row)?;
        Some(Self {
            total,
            tools: read_series(&row["perClient"], total, tool_key),
            models: read_series(&row["perModel"], total, |key| key),
        })
    }

    pub(crate) fn add(&mut self, other: &Self) {
        self.total.add(other.total);
        for (target, source) in [
            (&mut self.tools, &other.tools),
            (&mut self.models, &other.models),
        ] {
            for (name, amount) in source {
                target.entry(name.clone()).or_default().add(*amount);
            }
        }
    }
}

fn tool_key(key: &str) -> &str {
    match key {
        "antigravity-cli" => "antigravity",
        _ => key,
    }
}

fn read_series(
    value: &Value,
    total: TrendAmount,
    canonical_key: impl Fn(&str) -> &str,
) -> TrendSeries {
    let mut series = TrendSeries::new();
    for (key, value) in value.as_object().into_iter().flatten() {
        if key.trim().is_empty() || key.len() > 256 || key.chars().any(char::is_control) {
            continue;
        }
        if let Some(amount) = TrendAmount::read(value) {
            series
                .entry(canonical_key(key).to_owned())
                .or_default()
                .add(amount);
        }
    }
    validate_series(total, &mut series);
    series
}

pub(crate) fn validate_series(total: TrendAmount, series: &mut TrendSeries) {
    let tokens = series.values().map(|amount| amount.tokens).sum::<u128>();
    if tokens > total.tokens {
        // Impossible attribution does not erase a valid headline.
        series.clear();
        return;
    }
    let usd = series.values().map(|amount| amount.usd).sum::<f64>();
    let priced = series
        .values()
        .map(|amount| amount.tokens - amount.unpriced)
        .sum::<u128>();
    let priced_total = total.tokens - total.unpriced;
    let tolerance = (total.usd.abs() * 1e-12).max(1e-9);
    if usd > total.usd + tolerance
        || priced > priced_total
        || (priced == priced_total && priced > 0 && total.usd - usd > tolerance)
    {
        for amount in series.values_mut() {
            amount.usd = 0.0;
            amount.unpriced = amount.tokens;
        }
    }
}

pub(super) fn read(rows: &[Value]) -> Option<TrendDays> {
    let mut days = TrendDays::new();
    for row in rows {
        let date = super::parse_date(row["date"].as_str()?)?;
        if days.insert(date, TrendDay::read(row)?).is_some() {
            return None;
        }
    }
    Some(days)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn merges_independent_tool_and_model_totals_with_partial_prices() {
        let date = "2026-12-16".parse().unwrap();
        let a = read(&[json!({
            "date": date, "tokens": 100, "cost": 1.0,
            "perClient": {"codex": {"tokens": 60, "cost": 0.6}, "claude": {"tokens": 40, "cost": 0.4}},
            "perModel": {"same-model": {"tokens": 70, "cost": 0.7}},
        })]).unwrap();
        let b = read(&[json!({
            "date": date, "tokens": 200,
            "perClient": {"claude": {"tokens": 200}},
            "perModel": {"same-model": {"tokens": 200}},
        })])
        .unwrap();
        let mut day = a[&date].clone();
        day.add(&b[&date]);
        assert_eq!(
            day.total,
            TrendAmount {
                tokens: 300,
                usd: 1.0,
                unpriced: 200
            }
        );
        assert_eq!(day.tools["claude"].tokens, 240);
        assert_eq!(day.models["same-model"].tokens, 270);
        assert_eq!(day.models["same-model"].unpriced, 200);
    }

    #[test]
    fn rejects_impossible_breakdown_without_discarding_headline() {
        let day = TrendDay::read(&json!({
            "tokens": 7,
            "perClient": {"codex": {"tokens": 5}, "claude": {"tokens": 4}},
            "perModel": {"known-model": {"tokens": 3}},
        }))
        .unwrap();
        assert_eq!(day.total.tokens, 7);
        assert!(day.tools.is_empty());
        assert_eq!(day.models["known-model"].tokens, 3);
    }

    #[test]
    fn contradictory_series_prices_do_not_become_complete_when_filtered() {
        let day = TrendDay::read(&json!({
            "tokens": 100, "cost": 1.0,
            "perClient": {"codex": {"tokens": 100, "cost": 0.5}},
            "perModel": {"fixture-model": {"tokens": 100, "cost": 2.0}}
        }))
        .unwrap();
        assert_eq!(day.total.usd, 1.0);
        assert_eq!(
            day.tools["codex"],
            TrendAmount {
                tokens: 100,
                usd: 0.0,
                unpriced: 100
            }
        );
        assert_eq!(
            day.models["fixture-model"],
            TrendAmount {
                tokens: 100,
                usd: 0.0,
                unpriced: 100
            }
        );
    }
}
