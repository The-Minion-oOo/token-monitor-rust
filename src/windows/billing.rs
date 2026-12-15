use super::{
    BenchmarkEvent,
    billing_calendar::{Calendar, Origin},
    billing_history, currency, dashboard_window, emit_benchmark,
    subscriptions::Subscriptions,
    top_ups::{Expense, Ledger},
};
use chrono::{Local, NaiveDate};
use eframe::egui::{Context, Ui, ViewportId};
use std::path::Path;

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(super) enum List {
    #[default]
    Plans,
    Payments,
}

#[derive(Default)]
pub(super) struct DashboardView {
    list: List,
    pub(super) calendar: Calendar,
    pub(super) history: billing_history::View,
    summary: Option<Summary>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Frame {
    pub day: NaiveDate,
    pub rates: currency::BillingRates,
    pub costs: [Option<f64>; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub(super) struct Summary {
    pub month: Option<f64>,
    pub annualized: Option<f64>,
    pub usage_value: Option<f64>,
    pub value_multiple: Option<f64>,
}

impl Summary {
    fn from_expenses(expenses: &[Expense]) -> Self {
        let paid = |row: &Expense| {
            row.monthly_plans_usd
                .zip(row.month_topups_usd)
                .map(|(plans, topups)| plans + topups)
        };
        let month = expenses
            .iter()
            .try_fold(0.0, |sum, row| Some(sum + paid(row)?))
            .filter(|total| total.is_finite());
        let annualized = month
            .map(|total| total * 12.0)
            .filter(|total| total.is_finite());
        let (spend, api) = expenses
            .iter()
            .filter_map(|row| {
                row.multiple?;
                paid(row).zip(row.api_cost_usd)
            })
            .fold((0.0, 0.0), |(spent, cost), (paid, api)| {
                (spent + paid, cost + api)
            });
        let value_multiple = (spend > 0.0 && spend.is_finite() && api.is_finite())
            .then(|| api / spend)
            .filter(|multiple| multiple.is_finite());
        Self {
            month,
            annualized,
            usage_value: value_multiple.map(|_| api),
            value_multiple,
        }
    }
}

pub(super) struct Billing {
    pub plans: Subscriptions,
    pub top_ups: Ledger,
}

impl Billing {
    pub(super) fn open(path: &Path) -> Self {
        Self {
            plans: Subscriptions::open(path),
            top_ups: Ledger::open(path),
        }
    }

    pub(super) fn dashboard(
        &mut self,
        ui: &mut Ui,
        frame: Frame,
        view: &mut DashboardView,
        benchmark: bool,
    ) {
        let today = self.top_ups.today();
        let costs = if frame.day == today {
            frame.costs
        } else {
            if frame.day != Local::now().date_naive() {
                ui.ctx().request_repaint_of(ViewportId::ROOT);
            }
            [None; 2]
        };
        let summary = Summary::from_expenses(&self.top_ups.monthly_expenses(
            today,
            &self.plans,
            frame.rates,
            costs,
        ));
        let display = frame.rates.display();
        let amount = |value: Option<f64>| {
            value.map_or_else(
                || "Unavailable".to_owned(),
                |value| display.cost(value, 0, 0),
            )
        };
        let multiple = summary.value_multiple.map_or_else(
            || "Unavailable".to_owned(),
            |ratio| {
                if ratio < 0.1 {
                    "<0.1×".to_owned()
                } else {
                    format!("{ratio:.1}×")
                }
            },
        );
        super::data_card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.vertical(|ui| {
                    ui.small("Monthly spend");
                    ui.strong(amount(summary.month));
                    ui.small(format!("{} annualized", amount(summary.annualized)));
                });
                ui.vertical(|ui| {
                    ui.small("This month’s API value");
                    ui.strong(amount(summary.usage_value));
                });
                ui.vertical(|ui| {
                    ui.small("This month’s value multiple");
                    ui.strong(multiple);
                });
            });
        });
        view.history.draw(
            ui,
            today,
            &self.plans,
            &self.top_ups,
            frame.rates,
            benchmark,
        );
        let old = view.list;
        ui.horizontal(|ui| {
            ui.selectable_value(&mut view.list, List::Plans, "Plans");
            ui.selectable_value(&mut view.list, List::Payments, "Top-ups and balances");
        });
        if old != view.list {
            self.close_dialogs(ui.ctx(), ui.ctx().viewport_id());
        }
        if let Some(entry) = view.calendar.draw(
            ui,
            today,
            &self.plans,
            &self.top_ups,
            frame.rates,
            benchmark,
        ) {
            let viewport = ui.ctx().viewport_id();
            let target = match entry {
                Origin::Plan(index) if self.plans.edit_calendar_entry(index, ui.ctx()) => {
                    self.top_ups.close_dialogs(viewport);
                    Some(List::Plans)
                }
                Origin::Record(index) if self.top_ups.edit_calendar_entry(index, ui.ctx()) => {
                    self.plans.close_dialogs(viewport);
                    Some(List::Payments)
                }
                _ => None,
            };
            if let Some(target) = target {
                view.list = target;
            } else {
                ui.small("An edit is open in the other window.");
            }
        }
        match view.list {
            List::Plans => self.plans.ui(ui, frame.rates),
            List::Payments => self.top_ups.ui(ui, today, &self.plans, frame.rates, costs),
        }
        if benchmark && view.summary != Some(summary) {
            view.summary = Some(summary);
            emit_benchmark(BenchmarkEvent::DashboardBilling { summary });
        }
    }

    pub(super) fn close_dialogs(&mut self, ctx: &Context, viewport: ViewportId) {
        let plan_closed = self.plans.close_dialogs(viewport);
        let record_closed = self.top_ups.close_dialogs(viewport);
        if plan_closed || record_closed {
            repaint(ctx);
        }
    }
}

pub(super) fn repaint(ctx: &Context) {
    ctx.request_repaint_of(ViewportId::ROOT);
    ctx.request_repaint_of(dashboard_window::id());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::Tool;

    #[test]
    fn usage_value_pairs_each_priced_provider_with_its_own_spend() {
        let mut expenses = [
            Expense {
                tool: Tool::Codex,
                monthly_plans_usd: Some(40.0),
                month_topups_usd: Some(20.0),
                api_cost_usd: Some(150.0),
                multiple: Some(2.5),
            },
            Expense {
                tool: Tool::Claude,
                monthly_plans_usd: Some(20.0),
                month_topups_usd: Some(0.0),
                api_cost_usd: None,
                multiple: None,
            },
        ];
        assert_eq!(
            Summary::from_expenses(&expenses),
            Summary {
                month: Some(80.0),
                annualized: Some(960.0),
                usage_value: Some(150.0),
                value_multiple: Some(2.5),
            }
        );

        expenses[1].api_cost_usd = Some(10.0);
        expenses[1].multiple = Some(0.5);
        let combined = Summary::from_expenses(&expenses);
        assert_eq!(combined.usage_value, Some(160.0));
        assert_eq!(combined.value_multiple, Some(2.0));

        expenses[0].month_topups_usd = None;
        expenses[0].multiple = None;
        let incomplete = Summary::from_expenses(&expenses);
        assert_eq!(incomplete.month, None);
        assert_eq!(incomplete.annualized, None);
        assert_eq!(incomplete.usage_value, Some(10.0));
        assert_eq!(incomplete.value_multiple, Some(0.5));
    }
}
