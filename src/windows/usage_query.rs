//! What a plugin may ask about the usage: the tokens of each model in a period.
//!
//! An answer has no sessions, projects, paths or devices, so a plugin can't get them by mistake.
//! It covers the devices that are chosen in the Dashboard. Totals that are incomplete or don't
//! add up are unavailable instead of estimated.

use super::hub_receiver::AGE_REFRESH;
use super::{Period, TrayApp, model_settings};
use crate::desktop_plugins::Plugin;
use crate::hub::history::dashboard::DeviceHistories;
use crate::usage::{ModelReport, ModelTotal, Tokens};
use chrono::{DateTime, Local, NaiveDate, Utc};
use eframe::egui::Context;
use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Answer {
    /// The user did not allow it.
    Denied,
    /// The usage is still being read.
    Checking,
    Unavailable,
    /// Another device did not send its models for these days.
    Missing,
    Ready(Arc<[ModelTotal]>),
}

/// An answer with what it was asked for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Reply {
    pub period: Period,
    /// Changes with the devices in the Dashboard.
    pub scope: u64,
    pub answer: Answer,
}

/// Everything an answer depends on, to add it up again only after a change.
struct Inputs {
    period: Period,
    /// Changes with the devices and what they reported. Without other devices there is none.
    scope: Option<u64>,
    /// Moves on with this computer's usage.
    usage: u64,
    stale: bool,
    day: NaiveDate,
    days: Result<Weak<DeviceHistories>, Answer>,
    /// What a device reported expires with time.
    until: DateTime<Utc>,
}

impl Inputs {
    fn hold(&self, next: &Self, now: DateTime<Utc>) -> bool {
        let same_days = match (&self.days, &next.days) {
            (Ok(held), Ok(next)) => held.ptr_eq(next),
            (Err(held), Err(next)) => held == next,
            _ => false,
        };
        same_days
            && (self.period, self.scope, self.usage, self.stale, self.day)
                == (next.period, next.scope, next.usage, next.stale, next.day)
            && now < self.until
            && self.until <= now + AGE_REFRESH
    }
}

/// The model with the most tokens, under the name that the views show.
pub(super) fn top_model(answer: &Answer, aliases: &model_settings::Aliases) -> Option<String> {
    let Answer::Ready(models) = answer else {
        return None;
    };
    let mut tokens = BTreeMap::<&str, u64>::new();
    for model in models.iter().filter(|model| !model.name.is_empty()) {
        let sum = tokens
            .entry(model_settings::label(aliases, &model.name))
            .or_default();
        *sum = sum.saturating_add(model.tokens);
    }
    // The first name wins between equal ones.
    let top = tokens.into_iter().rev().max_by_key(|&(_, tokens)| tokens)?;
    Some(top.0.to_owned())
}

/// The last answer with what it was read from.
#[derive(Default)]
pub(super) struct Kept(Option<(Inputs, Answer)>);

impl TrayApp {
    pub(super) fn model_totals(&mut self, plugin: Plugin, period: Period, ctx: &Context) -> Answer {
        if !self.plugins.reads_models(plugin) {
            self.kept_models = Kept::default();
            return Answer::Denied;
        }
        self.read_model_totals(period, ctx)
    }

    pub(super) fn read_model_totals(&mut self, period: Period, ctx: &Context) -> Answer {
        let scope = self.dashboard_window.device_scope();
        let now = Utc::now();
        let mut until = now + AGE_REFRESH;
        // Days before today come from the history of the other devices.
        let mut days = Err(Answer::Missing);
        if let Some(scope) = &scope
            && period.derived().is_some()
        {
            let history = if scope.uses_hosted_hub() {
                self.dashboard_window.dashboard_hosted_history()
            } else {
                self.hub_receiver.dashboard_history(true, ctx)
            };
            if let Some(history) = &history
                && let Some(end) = scope.next_history_day(history, now)
                && let Ok(wait) = (end - now).to_std()
            {
                until = until.min(end);
                ctx.request_repaint_after(wait);
            }
            days = history.ok_or(if self.hub_receiver.reads_dashboard_history() {
                Answer::Checking
            } else {
                Answer::Missing
            });
        }
        let inputs = Inputs {
            period,
            scope: scope.as_ref().map(|scope| scope.generation()),
            usage: self.usage_revision,
            stale: self.hub_stale,
            day: Local::now().date_naive(),
            days: days.as_ref().map(Arc::downgrade).map_err(Answer::clone),
            until,
        };
        if let Some((held, answer)) = &self.kept_models.0
            && held.hold(&inputs, now)
        {
            return answer.clone();
        }
        let local = || self.local_model_totals(period);
        let answer = match scope {
            None => local(),
            Some(scope) => {
                let days = days.as_deref().map_err(Answer::clone);
                scope.model_totals(period, local, days, now)
            }
        };
        self.kept_models = Kept(Some((inputs, answer.clone())));
        answer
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
fn totals(report: &ModelReport) -> Option<Arc<[ModelTotal]>> {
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
            unsorted: Default::default(),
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
        assert_eq!(
            local(Some(&empty), false, true),
            Answer::Ready(Arc::default())
        );
    }

    #[test]
    fn totals_are_added_up_again_only_after_a_change() {
        let root = tempfile::tempdir().unwrap();
        let config = crate::usage::Config::fixture(root.path());
        std::fs::create_dir_all(config.state_root()).unwrap();
        let options = crate::windows::Options {
            config,
            benchmark: true,
            plugins_safe_mode: false,
            claude_statusline: false,
            claude_history_profile: None,
            tray_start: false,
            hub: None,
            isolated_profile: true,
            new_profile: true,
            scanner_override: None,
        };
        let ctx = Context::default();
        let mut app = TrayApp::new(ctx.clone(), options, None).unwrap();
        let read = |app: &mut TrayApp, period| {
            // An answer that was kept still says this.
            let answer = app.read_model_totals(period, &ctx);
            app.kept_models.0.as_mut().unwrap().1 = Answer::Missing;
            answer != Answer::Missing
        };
        assert!(read(&mut app, Period::Today) && !read(&mut app, Period::Today));
        app.usage_revision += 1;
        assert!(read(&mut app, Period::Today) && !read(&mut app, Period::Today));
        assert!(read(&mut app, Period::Week) && !read(&mut app, Period::Week));
        app.hub_stale = true;
        assert!(read(&mut app, Period::Week) && !read(&mut app, Period::Week));
        // The clock may also go back.
        for until in [Utc::now(), Utc::now() + 10 * AGE_REFRESH] {
            app.kept_models.0.as_mut().unwrap().0.until = until;
            assert!(read(&mut app, Period::Week) && !read(&mut app, Period::Week));
        }
        // Without the permission nothing stays.
        let denied = app.model_totals(Plugin::ModelIntelligence, Period::Week, &ctx);
        assert!(denied == Answer::Denied && app.kept_models.0.is_none());
    }
}
