use crate::scanner_report::ModelReport;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Totals {
    pub(super) tokens: String,
    pub(super) estimated_usd: Option<f64>,
    pub(super) unpriced_tokens: String,
}

impl Totals {
    pub(super) fn new(tokens: u128, estimated_usd: f64, unpriced_tokens: u128) -> Self {
        Self {
            tokens: tokens.to_string(),
            estimated_usd: crate::scanner_report::known_cost(
                estimated_usd,
                tokens,
                unpriced_tokens,
            )
            .then_some(estimated_usd),
            unpriced_tokens: unpriced_tokens.to_string(),
        }
    }

    pub(super) fn counts(&self) -> Option<(u128, u128)> {
        let tokens: u128 = self.tokens.parse().ok()?;
        let unpriced: u128 = self.unpriced_tokens.parse().ok()?;
        (tokens <= u128::from(u64::MAX) * 2
            && unpriced <= tokens
            && self
                .estimated_usd
                .is_none_or(|cost| cost.is_finite() && cost >= 0.0))
        .then_some((tokens, unpriced))
    }
}

impl From<&ModelReport> for Totals {
    fn from(report: &ModelReport) -> Self {
        let (cost, unpriced) = report.pricing_totals();
        Self::new(report.total_tokens(), cost, unpriced)
    }
}
