use super::super::dashboard_day::DayDetail;
use super::super::{Palette, model_chart, model_settings};
use super::{Cell, ModelTrends, TrendAmount};
use crate::hub::history::dashboard::trends::TrendDay;
use crate::usage::{ModelUsage, Tool};
use chrono::NaiveDate;
use eframe::egui::Color32;
use std::cmp::Reverse;
use std::collections::BTreeMap;

fn amount(tokens: u128, price: Option<&ModelUsage>) -> TrendAmount {
    price.map_or(
        TrendAmount {
            tokens,
            usd: 0.0,
            unpriced: tokens,
        },
        |price| TrendAmount {
            tokens,
            usd: price.cost_usd,
            unpriced: price.unpriced_tokens.into(),
        },
    )
}

pub(super) fn scoped_details(
    date: NaiveDate,
    report: &TrendDay,
    aliases: &model_settings::Aliases,
    palette: Palette,
) -> Vec<DayDetail> {
    let tools = report.tools.iter().map(|(id, usage)| {
        let tool = Tool::ALL.into_iter().find(|tool| tool.id() == id);
        let label = tool.map_or_else(|| id.clone(), |tool| tool.name().to_owned());
        let color = tool.map_or(palette.secondary, |tool| palette.tool_color(tool));
        (label, color, *usage)
    });
    let models = report.models.iter().map(|(id, usage)| {
        let label = model_settings::label(aliases, id);
        (label.to_owned(), palette.model_color(id), *usage)
    });
    let mut result = Vec::with_capacity(2);
    for (by_model, mut series) in [(false, tools.collect::<Vec<_>>()), (true, models.collect())] {
        series.sort_by(|a, b| (Reverse(a.2.tokens), &a.0).cmp(&(Reverse(b.2.tokens), &b.0)));
        if !by_model || !series.is_empty() {
            result.push(DayDetail {
                date,
                by_model,
                usage: report.total,
                series,
            });
        }
    }
    result
}

/// The day by tool, then by model when its models are known.
pub(super) fn details(
    cell: &Cell,
    trends: Option<&ModelTrends>,
    aliases: &model_settings::Aliases,
    palette: Palette,
) -> Vec<DayDetail> {
    let Some(counts) = cell.by_tool else {
        return Vec::new();
    };
    // `Cell` keeps a price only when its report covers the same tokens.
    let prices = trends
        .filter(|_| cell.price.is_some())
        .and_then(|trends| trends.pricing.as_ref()?.get(&cell.day));
    let models = trends.and_then(|trends| trends.days.get(&cell.day));
    let mut tools = Vec::new();
    let mut named = BTreeMap::<&str, (Color32, TrendAmount)>::new();
    let mut known = false;
    for (tool, count) in Tool::ALL.into_iter().zip(counts).filter(|row| row.1 > 0) {
        let price = prices.and_then(|report| report.tools.get(&tool));
        tools.push((
            tool.name().to_owned(),
            palette.tool_color(tool),
            amount(count.into(), price),
        ));
        let (rows, rest) = model_chart::reconcile_tool_models(
            models.and_then(|models| models.get(&tool)),
            count.into(),
        );
        for (model, &tokens) in rows.into_iter().flatten().filter(|row| *row.1 > 0) {
            known = true;
            let price = prices.and_then(|report| report.models.get(&tool)?.get(model));
            let part = amount(tokens.into(), price);
            let (_, sum) = named
                .entry(model_settings::label(aliases, model))
                .or_insert((palette.model_color(model), TrendAmount::default()));
            sum.tokens += part.tokens;
            sum.usd += part.usd;
            sum.unpriced += part.unpriced;
        }
        if rest > 0 {
            let (_, sum) = named
                .entry(model_chart::UNAVAILABLE)
                .or_insert((palette.secondary, TrendAmount::default()));
            sum.tokens += rest;
            sum.unpriced += rest;
        }
    }
    let price = cell.price.filter(|_| cell.known_cost().is_some());
    let tokens = cell.total.unwrap_or(0);
    let usage = TrendAmount {
        tokens,
        usd: price.map_or(0.0, |price| price.usd),
        unpriced: price.map_or(tokens, |price| price.unpriced),
    };
    let detail = |by_model, mut series: Vec<(String, Color32, TrendAmount)>| {
        series.sort_by(|a, b| (Reverse(a.2.tokens), &a.0).cmp(&(Reverse(b.2.tokens), &b.0)));
        DayDetail {
            date: cell.day,
            by_model,
            usage,
            series,
        }
    };
    let mut result = vec![detail(false, tools)];
    if known {
        let models = named
            .into_iter()
            .map(|(label, (color, usage))| (label.to_owned(), color, usage))
            .collect();
        result.push(detail(true, models));
    }
    result
}
