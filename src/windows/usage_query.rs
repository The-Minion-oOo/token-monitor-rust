//! What a plugin may ask about the usage: the tokens of each model in a period.
//!
//! An answer has no sessions, projects, paths or devices, so a plugin can't get them by mistake.
//! It covers the devices that are chosen in the Dashboard. Totals that are incomplete or don't
//! add up are unavailable instead of estimated.

use super::{Period, TrayApp};
use crate::desktop_plugins::Plugin;
use crate::usage::{ModelReport, ModelTotal, Tokens};
use chrono::Utc;
use eframe::egui::Context;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Answer {
    /// The user did not allow it.
    Denied,
    /// The usage is still being read.
    Checking,
    Unavailable,
    /// Another device did not send its models for these days.
    Missing,
    Ready(Vec<ModelTotal>),
}

/// An answer with what it was asked for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Reply {
    pub period: Period,
    /// Changes with the devices in the Dashboard.
    pub scope: u64,
    pub answer: Answer,
}

impl TrayApp {
    pub(super) fn model_totals(&mut self, plugin: Plugin, period: Period, ctx: &Context) -> Answer {
        if !self.plugins.reads_models(plugin) {
            return Answer::Denied;
        }
        let Some(scope) = self.dashboard_window.device_scope() else {
            return self.local_model_totals(period);
        };
        let now = Utc::now();
        // Days before today come from the history of the other devices.
        let mut days = Err(Answer::Missing);
        if period.derived().is_some() {
            let history = if scope.uses_hosted_hub() {
                self.dashboard_window.dashboard_hosted_history()
            } else {
                self.hub_receiver.dashboard_history(true, ctx)
            };
            if let Some(history) = &history
                && let Some(end) = scope.next_history_day(history, now)
                && let Ok(wait) = (end - now).to_std()
            {
                ctx.request_repaint_after(wait);
            }
            days = history.ok_or(if self.hub_receiver.reads_dashboard_history() {
                Answer::Checking
            } else {
                Answer::Missing
            });
        }
        let days = days.as_deref().map_err(Answer::clone);
        scope.model_totals(period, || self.local_model_totals(period), days, now)
    }

    fn local_model_totals(&self, period: Period) -> Answer {
        let fresh = self.usage_freshness();
        let retained = &self.retained_history_days;
        let usage = self
            .current_usage()
            .detail_for_period(period, fresh, retained);
        let (error, read) = match period {
            Period::Today => (self.recent_models_error, fresh.recent),
            Period::AllTime => (self.lifetime_error, fresh.lifetime),
            _ => (
                self.recent_models_error.or(self.history_error),
                fresh.recent && fresh.history,
            ),
        };
        let failed = error.is_some() || self.hub_stale;
        local(usage.pricing, failed, read && fresh.snapshot)
    }
}

/// The answer from the usage of this computer. `read` is set once all of it was read.
fn local(report: Option<&ModelReport>, failed: bool, read: bool) -> Answer {
    match report {
        _ if failed => Answer::Unavailable,
        _ if !read => Answer::Checking,
        Some(report) => totals(report).map_or(Answer::Unavailable, Answer::Ready),
        None => Answer::Unavailable,
    }
}

/// The models of a report, or nothing when they are more than its tools.
fn totals(report: &ModelReport) -> Option<Vec<ModelTotal>> {
    let mut models = BTreeMap::<&str, Tokens>::new();
    for (tool, rows) in &report.models {
        let mut total = 0_u64;
        for (name, usage) in rows {
            total = total.checked_add(usage.tokens.total())?;
            models.entry(name).or_default().add(usage.tokens).ok()?;
        }
        let tool = report.tools.get(tool);
        if total > tool.map_or(0, |usage| usage.tokens.total()) {
            return None;
        }
    }
    let models = models.into_iter().filter(|(_, tokens)| tokens.total() > 0);
    let rows = models.map(|(name, tokens)| ModelTotal {
        name: name.to_owned(),
        tokens: tokens.total(),
        output: Some(tokens.output + tokens.reasoning),
        cache_read: Some(tokens.cache_read),
        cache_write: Some(tokens.cache_write),
        unclassified: None,
    });
    Some(rows.collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::{ModelUsage, Tool};

    fn report(models: &[(Tool, &str, u64)], tools: &[(Tool, u64)]) -> ModelReport {
        let usage = |input| ModelUsage {
            tokens: Tokens {
                input,
                output: 2,
                cache_read: 3,
                cache_write: 4,
                reasoning: 1,
            },
            ..ModelUsage::default()
        };
        let mut rows = BTreeMap::<_, BTreeMap<_, _>>::new();
        for (tool, name, input) in models {
            let row = (name.to_string(), usage(*input));
            rows.entry(*tool).or_default().extend([row]);
        }
        let tools = tools.iter().map(|(tool, input)| (*tool, usage(*input)));
        ModelReport {
            day: Default::default(),
            tools: tools.collect(),
            models: rows,
            timing: None,
        }
    }

    #[test]
    fn a_model_of_two_tools_is_one_total() {
        let models = [
            (Tool::Codex, "gpt-6.2", 100),
            (Tool::Claude, "gpt-6.2", 20),
            (Tool::Claude, "opus", 5),
        ];
        let report = report(&models, &[(Tool::Codex, 100), (Tool::Claude, 1_000)]);
        let Answer::Ready(rows) = local(Some(&report), false, true) else {
            panic!("no totals")
        };
        assert_eq!(rows.len(), 2);
        let expected = ModelTotal {
            name: "gpt-6.2".into(),
            tokens: 140,
            output: Some(6),
            cache_read: Some(6),
            cache_write: Some(8),
            unclassified: None,
        };
        assert_eq!(rows[0], expected);
    }

    #[test]
    fn totals_that_do_not_add_up_or_are_missing_are_not_guessed() {
        let models = [(Tool::Codex, "gpt-6.2", 100)];
        let good = report(&models, &[(Tool::Codex, 100)]);
        let bad = report(&models, &[(Tool::Codex, 99)]);
        let unknown = report(&models, &[(Tool::Claude, 100)]);
        for report in [&bad, &unknown] {
            assert_eq!(local(Some(report), false, true), Answer::Unavailable);
        }
        assert_eq!(local(None, false, true), Answer::Unavailable);
        assert_eq!(local(Some(&good), true, true), Answer::Unavailable);
        assert_eq!(local(Some(&good), false, false), Answer::Checking);
        let empty = report(&[], &[]);
        assert_eq!(local(Some(&empty), false, true), Answer::Ready(Vec::new()));
    }
}
