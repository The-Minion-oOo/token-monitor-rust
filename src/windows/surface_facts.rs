//! What the Edge Dock, the floating bubble and the tray read from the app.

use super::{
    Period, RangeUsage, UsageView, export::Freshness, format_tokens, limit_readings::Quota,
};
use crate::live_rate;
use chrono::NaiveDate;
use serde::{Deserialize, Deserializer, de::DeserializeOwned};

pub(super) struct Facts<'a> {
    pub(super) usage: UsageView<'a>,
    pub(super) fresh: Freshness,
    pub(super) retained_days: &'a [NaiveDate],
    pub(super) quotas: &'a [Quota],
    pub(super) rate: Option<live_rate::Reading>,
}

impl<'a> Facts<'a> {
    pub(super) fn range(&self, period: Period) -> RangeUsage<'a> {
        self.usage
            .detail_for_period(period, self.fresh, self.retained_days)
    }
}

fn format_rate(value: f64) -> String {
    if value > 0.0 && value < 0.1 {
        "<0.1".to_owned()
    } else if value < 100.0 {
        format!("{value:.1}")
    } else {
        format_tokens(value.round() as u128)
    }
}

/// The rate and its unit. `None` is an idle meter.
pub(super) fn rate(
    reading: Option<live_rate::Reading>,
    per_minute: bool,
) -> (String, &'static str) {
    let unit = if per_minute { "TPM" } else { "tok/s" };
    let value = reading.map(|reading| {
        if per_minute {
            super::compact_tokens(reading.tokens_per_minute.round() as u128)
        } else {
            format_rate(reading.tokens_per_second)
        }
    });
    (value.unwrap_or_else(|| "—".into()), unit)
}

/// Reads a saved list and leaves out entries this version doesn't know.
/// `None` when there is no list.
pub(super) fn known_items<'de, D, T>(deserializer: D) -> Result<Option<Vec<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    Ok(match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::Array(items) => Some(
            items
                .into_iter()
                .filter_map(|item| T::deserialize(item).ok())
                .collect(),
        ),
        _ => None,
    })
}
