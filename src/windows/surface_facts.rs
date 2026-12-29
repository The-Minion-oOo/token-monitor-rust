//! What the Edge Dock, the floating bubble and the tray read from the app.

use super::{
    Period, RangeUsage, UsageView, export::Freshness, limit_readings::Quota, limits_view,
    model_settings::Aliases,
};
use crate::desktop_ui::Compact;
use crate::live_rate;
use crate::usage::{ClaudeProcessSession, HomeSession, Tool};
use chrono::NaiveDate;
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub(super) struct Facts<'a> {
    pub(super) usage: UsageView<'a>,
    pub(super) fresh: Freshness,
    pub(super) retained_days: &'a [NaiveDate],
    pub(super) quotas: &'a [Quota],
    pub(super) rate: Option<live_rate::Reading>,
    /// The fleet and local readings remain independent of the default for new items.
    pub(super) fleet_rate: Option<live_rate::Reading>,
    pub(super) local_rate: Option<live_rate::Reading>,
    /// How short counts are written.
    pub(super) compact: Compact,
    pub(super) details: Details<'a>,
}

/// What only the cards of the Edge Dock show.
#[derive(Clone, Copy)]
pub(super) struct Details<'a> {
    /// The sessions of this month as on Home, without their titles while those are hidden.
    pub(super) sessions: &'a [HomeSession],
    /// The ones that work before their usage is recorded.
    pub(super) started: &'a BTreeMap<String, ClaudeProcessSession>,
    /// Whether titles are shown.
    pub(super) titles: bool,
    pub(super) aliases: &'a Aliases,
    pub(super) rates: &'a live_rate::Tracker,
    pub(super) fleet_history:
        &'a std::collections::VecDeque<(std::time::Instant, live_rate::Reading)>,
    /// Every account of the enabled providers, also without a reading.
    pub(super) accounts: &'a [limits_view::Account],
}

impl<'a> Facts<'a> {
    pub(super) fn range(&self, period: Period) -> RangeUsage<'a> {
        self.usage
            .detail_for_period(period, self.fresh, self.retained_days)
    }

    /// Says that a total has the other devices, and whether some of them are missing.
    pub(super) fn all_devices_scope(
        &self,
        language: crate::desktop_locale::Language,
        period: Option<Period>,
    ) -> Option<&'static str> {
        use crate::desktop_locale::Text;
        let others = self.usage.others.filter(|others| others.any())?;
        Some(language.text(if others.is_partial(period) {
            Text::DashboardPartialDevices
        } else {
            Text::DashboardAllDevices
        }))
    }

    /// The tool of the session with the latest activity today.
    pub(super) fn recent_tool(&self) -> Option<Tool> {
        let sessions = &self.usage.snapshot?.sessions;
        let latest = sessions.iter().max_by_key(|session| session.last_active_ms);
        latest.map(|session| session.tool)
    }

    /// The rate and its unit. A dash stands for an idle meter.
    pub(super) fn rate_text(&self, per_minute: bool) -> (String, &'static str) {
        self.format_rate(self.rate, per_minute)
    }

    pub(super) fn rate_for(&self, all_devices: bool) -> Option<live_rate::Reading> {
        if all_devices && self.usage.others.is_some_and(|others| others.any()) {
            self.fleet_rate
        } else {
            self.local_rate
        }
    }

    pub(super) fn format_rate(
        &self,
        reading: Option<live_rate::Reading>,
        per_minute: bool,
    ) -> (String, &'static str) {
        let value = reading.map(|reading| {
            self.compact.rate(if per_minute {
                reading.tokens_per_minute
            } else {
                reading.tokens_per_second
            })
        });
        (value.unwrap_or_else(|| "—".into()), rate_unit(per_minute))
    }
}

/// What a rate is counted in.
pub(super) fn rate_unit(per_minute: bool) -> &'static str {
    if per_minute { "TPM" } else { "tok/s" }
}

/// The name of a range in the layouts.
pub(super) fn period_name(period: Period) -> &'static str {
    match period {
        Period::Today => "Today",
        Period::Yesterday => "Yesterday",
        Period::Week => "This week",
        Period::Last7 => "Last 7 days",
        Period::Last30 => "Last 30 days",
        Period::Month => "This month",
        Period::AllTime => "All time",
    }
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

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::usage::{ModelReport, ModelUsage, Session, Snapshot, Tokens, Tool};
    use crate::windows::limit_readings::{Provider, Window, tests::quota};
    use chrono::{Local, TimeDelta, Utc};

    fn session(tool: Tool, minutes: i64, input: u64) -> Session {
        serde_json::from_value(serde_json::json!({
            "tool": tool,
            "id": format!("fixture-{minutes}"),
            "last_active_ms": (Utc::now() - TimeDelta::minutes(minutes)).timestamp_millis(),
            "tokens": {"input": input, "output": 0, "cache_read": 0, "cache_write": 0, "reasoning": 0},
            "models": {},
        }))
        .unwrap()
    }

    /// Generated usage: 400 tokens today and $12.34 in total.
    /// The same facts with some of Codex unpriced.
    pub(in crate::windows) fn with_partial_facts<T>(read: impl FnOnce(&Facts<'_>) -> T) -> T {
        with_facts(None, |facts| {
            let mut lifetime = facts.usage.lifetime.unwrap().clone();
            lifetime
                .tools
                .get_mut(&Tool::Codex)
                .unwrap()
                .unpriced_tokens = 5;
            read(&Facts {
                usage: UsageView {
                    lifetime: Some(&lifetime),
                    ..facts.usage
                },
                ..*facts
            })
        })
    }

    pub(in crate::windows) fn with_facts<T>(
        rate: Option<crate::live_rate::Reading>,
        read: impl FnOnce(&Facts<'_>) -> T,
    ) -> T {
        let today = Local::now().date_naive();
        let tokens = |input, cache_read| Tokens {
            input,
            cache_read,
            ..Tokens::default()
        };
        let snapshot = Snapshot {
            day: today,
            total: 400,
            tools: [
                (Tool::Codex, tokens(40, 100)),
                (Tool::Claude, tokens(60, 200)),
            ]
            .into(),
            sessions: vec![
                session(Tool::Claude, 1, 60),
                session(Tool::Codex, 4, 40),
                session(Tool::Claude, 300, 300),
            ],
        };
        let price = |input, cost_usd| ModelUsage {
            tokens: tokens(input, 0),
            cost_usd,
            unpriced_tokens: 0,
        };
        let lifetime = ModelReport {
            unsorted: Default::default(),
            day: today,
            tools: [
                (Tool::Codex, price(1_000_000, 10.0)),
                (Tool::Claude, price(240_000, 2.34)),
            ]
            .into(),
            models: Default::default(),
            timing: None,
        };
        let quotas = [
            quota(
                Provider::CODEX,
                vec![
                    Window::timed(300, 36.0, Some(Utc::now() + TimeDelta::hours(3))),
                    Window::timed(10080, 91.0, None),
                ],
            ),
            quota(
                Provider::CLAUDE,
                vec![
                    Window::timed(300, 22.0, None),
                    Window::timed(10080, 43.0, None),
                ],
            ),
        ];
        read(&Facts {
            usage: UsageView {
                others: None,
                today,
                snapshot: Some(&snapshot),
                history: None,
                recent: None,
                lifetime: Some(&lifetime),
            },
            fresh: Freshness {
                snapshot: true,
                history: true,
                recent: true,
                lifetime: true,
            },
            retained_days: &[],
            quotas: &quotas,
            rate,
            fleet_rate: rate,
            local_rate: rate,
            compact: Compact::default(),
            details: Details {
                sessions: &[],
                started: &BTreeMap::new(),
                titles: true,
                aliases: &Aliases::new(),
                rates: &live_rate::Tracker::default(),
                fleet_history: &Default::default(),
                accounts: &[],
            },
        })
    }
}
