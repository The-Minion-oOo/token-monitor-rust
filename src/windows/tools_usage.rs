use super::appearance::Palette;
use super::display_options::Options;
use super::usage_rows::{self, Row, Value};
use super::{
    BenchmarkEvent, Period, RangeUsage, TrayApp, UsageView, currency, emit_benchmark,
    model_settings, motion,
};
use crate::desktop_locale::{self, Text};
use crate::desktop_look::marks::Mark;
use crate::scanner_report::{ByTool, ModelUsage};
use crate::usage::{ModelReport, Tool};
use chrono::Local;
use eframe::egui::Ui;
use std::collections::BTreeMap;

#[derive(Clone, PartialEq, serde::Serialize)]
pub(super) struct BenchmarkRow {
    tool: Tool,
    tokens: u128,
    cost: Option<f64>,
    unpriced: Option<u64>,
    models: Vec<(String, u64)>,
}

fn ordered_models(models: &BTreeMap<String, ModelUsage>) -> Vec<(&String, &ModelUsage)> {
    let mut rows: Vec<_> = models.iter().collect();
    rows.sort_unstable_by(|(left_name, left), (right_name, right)| {
        right
            .tokens
            .total()
            .cmp(&left.tokens.total())
            .then_with(|| right.cost_usd.total_cmp(&left.cost_usd))
            .then_with(|| left_name.cmp(right_name))
    });
    rows
}

fn report_tools(
    ui: &Ui,
    period: Period,
    usage: &RangeUsage<'_>,
    tools: &[Tool],
    aliases: &model_settings::Aliases,
) {
    let Some(totals) = usage.totals else { return };
    let rows: Vec<_> = tools
        .iter()
        .map(|&tool| {
            let price = usage.pricing.and_then(|report| report.tools.get(&tool));
            let models = usage.pricing.and_then(|report| report.models.get(&tool));
            BenchmarkRow {
                tool,
                tokens: totals[tool.index()],
                cost: price.map(|price| price.cost_usd),
                unpriced: price.map(|price| price.unpriced_tokens),
                models: models
                    .into_iter()
                    .flat_map(ordered_models)
                    .map(|(name, usage)| {
                        (
                            model_settings::label(aliases, name).to_owned(),
                            usage.tokens.total(),
                        )
                    })
                    .collect(),
            }
        })
        .collect();
    let id = ui.make_persistent_id("tool-usage-benchmark");
    let changed = ui.data_mut(|data| {
        if data
            .get_temp::<(Period, Vec<BenchmarkRow>)>(id)
            .is_some_and(|(saved_period, saved_rows)| saved_period == period && saved_rows == rows)
        {
            return false;
        }
        data.insert_temp(id, (period, rows.clone()));
        true
    });
    if changed {
        emit_benchmark(BenchmarkEvent::ToolUsage { period, rows });
    }
}

/// The report with the Chinese version of Qoder in the row of the international one, unless the
/// sum is too large.
fn join_qoder(report: &ModelReport) -> Option<ModelReport> {
    let (one, other) = (Tool::Qoder, Tool::QoderCn);
    let mut report = report.clone();
    if let Some(usage) = report.tools.remove(&other) {
        report.tools.entry(one).or_default().add(usage).ok()?;
    }
    for (model, usage) in report.models.remove(&other).unwrap_or_default() {
        let models = report.models.entry(one).or_default();
        models.entry(model).or_default().add(usage).ok()?;
    }
    Some(report)
}

impl TrayApp {
    pub(super) fn tools_usage_ui(&mut self, ui: &mut Ui) {
        self.tools_view.switch = false;
        let period = self.period;
        let data = UsageView::current(
            Local::now().date_naive(),
            self.snapshot.as_ref(),
            self.history.as_ref(),
            self.recent_models.as_ref(),
            self.lifetime.as_ref(),
        )
        .with(&self.all_devices);
        let usage =
            data.detail_for_period(period, self.usage_freshness(), &self.retained_history_days);
        let Some(totals) = usage.totals else {
            let range_error = match period {
                Period::Today => None,
                Period::AllTime => self.lifetime_error,
                _ => self.history_error,
            };
            // The line below the total tells what is missing.
            usage_rows::ghosts(ui, None, self.message.or(range_error).is_none());
            return;
        };
        let mut totals = totals;
        let mut tools = self.tool_list.listed(totals);
        let mut joined = None;
        let versions = [Tool::Qoder, Tool::QoderCn];
        if !Options::of(ui.ctx()).separate_qoder && versions.iter().all(|tool| tools.contains(tool))
        {
            joined = usage.pricing.and_then(join_qoder);
            // Both rows stay when their costs can't be added.
            if joined.is_some() == usage.pricing.is_some() {
                let [one, other] = versions.map(Tool::index);
                totals[one] += std::mem::take(&mut totals[other]);
                tools = self.tool_list.listed(totals);
            }
        }
        if self.benchmark {
            report_tools(ui, period, &usage, &tools, &self.model_settings.aliases);
        }
        let rest = usage
            .tokens()
            .unwrap_or(0)
            .saturating_sub(totals.iter().sum());
        self.tools_view.show(
            ui,
            &tools,
            (totals, rest),
            joined.as_ref().or(usage.pricing),
            self.currency.display(),
            &self.model_settings.aliases,
        );
    }
}

/// What the Tools view remembers: the open tool, and whether open tools list their models.
#[derive(Default)]
pub(super) struct View {
    open: Option<String>,
    models: bool,
    /// Whether the open tool has both its tokens and its models to show.
    pub(super) switch: bool,
}

impl View {
    /// The switch for the open tool, for the row of buttons below the view.
    pub(super) fn switch(&mut self, ui: &mut Ui, room: f32) {
        let names = [
            desktop_locale::phrase(ui, "Tokens"),
            desktop_locale::text(ui, desktop_locale::Text::Models),
        ];
        if let Some(models) = usage_rows::switch(ui, names, self.models, room) {
            self.models = models;
        }
    }

    fn show(
        &mut self,
        ui: &mut Ui,
        tools: &[Tool],
        (totals, rest): (ByTool<u128>, u128),
        report: Option<&ModelReport>,
        currency: currency::Display,
        aliases: &model_settings::Aliases,
    ) {
        let most = tools.iter().map(|tool| totals[tool.index()]).max();
        let Some(peak) = most.max((rest > 0).then_some(rest)) else {
            let reason = "No tool usage in this period";
            usage_rows::ghosts(ui, Some(reason), false);
            return;
        };
        let palette = Palette::workspace(ui);
        let models = |tool: Tool| {
            let models = report.and_then(|report| report.models.get(&tool));
            models.filter(|models| !models.is_empty())
        };
        let open = tools
            .iter()
            .find(|tool| self.open.as_deref() == Some(tool.id()));
        self.switch = open.is_some_and(|&tool| models(tool).is_some());
        super::page_scroll().id_salt("tools-usage").show(ui, |ui| {
            for (place, &tool) in tools.iter().enumerate() {
                let tokens = totals[tool.index()];
                let price = report.and_then(|report| report.tools.get(&tool));
                let row = Row {
                    key: tool.id(),
                    style: &|| (Mark::Tool(tool), palette.tool_color(tool)),
                    name: tool.name(),
                    hint: None,
                    tokens,
                    cost: price.map(|price| (price.cost_usd, price.unpriced_tokens.into())),
                    length: usage_rows::length(tokens as f64, peak as f64),
                };
                let detail = price.map(|price| {
                    let models = models(tool).filter(|_| self.models);
                    move |ui: &mut Ui| match models {
                        Some(models) => show_models(ui, tokens, models, currency, aliases),
                        None => usage_rows::categories(ui, tokens, price.tokens),
                    }
                });
                motion::reorder(ui, row.key, place, |ui| {
                    usage_rows::show(ui, &row, currency, &mut self.open, detail);
                });
            }
            if rest > 0 {
                let row = Row {
                    key: "",
                    style: &|| (Mark::Vendor(None), palette.secondary),
                    name: desktop_locale::text(ui, Text::RibbonUnclassified),
                    hint: None,
                    tokens: rest,
                    cost: None,
                    length: usage_rows::length(rest as f64, peak as f64),
                };
                let detail = None::<fn(&mut Ui)>;
                usage_rows::show(ui, &row, currency, &mut self.open, detail);
            }
        });
    }
}

/// The models of an open tool, with their share of its tokens.
fn show_models(
    ui: &mut Ui,
    total: u128,
    models: &BTreeMap<String, ModelUsage>,
    currency: currency::Display,
    aliases: &model_settings::Aliases,
) {
    let share = |tokens| Some(usage_rows::percent(tokens, total));
    let mut rest = total;
    for (model, usage) in ordered_models(models) {
        let tokens = u128::from(usage.tokens.total());
        let name = model_settings::label(aliases, model);
        if tokens > 0 {
            usage_rows::metric(ui, name, share(tokens), Value::Tokens(tokens));
        } else if usage.cost_usd > 0.0 {
            let cost = currency.dashboard_cost(desktop_locale::language(ui), usage.cost_usd);
            usage_rows::metric(ui, name, None, Value::Cost(cost));
        }
        rest = rest.saturating_sub(tokens);
    }
    if rest > 0 {
        let name = desktop_locale::text(ui, Text::RibbonUnclassified);
        usage_rows::metric(ui, name, share(rest), Value::Tokens(rest));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_locale::Language;
    use crate::scanner_report::Tokens;
    use crate::windows::appearance::TextSize;
    use crate::windows::usage_rows::tests::{frame, galleys, press};
    use eframe::egui::{Context, RawInput, Rect};

    #[test]
    fn expanded_models_sort_by_tokens_then_cost_then_id() {
        let models = [
            ("gamma", 100, 0.70),
            ("alpha", 100, 0.10),
            ("delta", 101, 0.01),
            ("beta", 100, 0.70),
        ]
        .map(|(name, input, cost_usd)| {
            (
                name.to_owned(),
                ModelUsage {
                    tokens: Tokens {
                        input,
                        ..Default::default()
                    },
                    cost_usd,
                    ..Default::default()
                },
            )
        });
        let models = BTreeMap::from(models);
        let rows = ordered_models(&models);
        let names: Vec<_> = rows.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["delta", "beta", "gamma", "alpha"]);
        assert_eq!(
            rows.iter().map(|(_, row)| row.tokens.total()).sum::<u64>(),
            401
        );
        assert!((rows.iter().map(|(_, row)| row.cost_usd).sum::<f64>() - 1.51).abs() < 1e-12);
    }

    fn usage(input: u64, cost_usd: f64) -> ModelUsage {
        ModelUsage {
            tokens: Tokens {
                input,
                ..Tokens::default()
            },
            cost_usd,
            ..ModelUsage::default()
        }
    }

    #[test]
    fn both_versions_of_qoder_can_share_a_row() {
        let (one, other) = (Tool::Qoder, Tool::QoderCn);
        let models = |input, cost| BTreeMap::from([("auto".to_owned(), usage(input, cost))]);
        let mut report = ModelReport {
            unsorted: Default::default(),
            timing: Default::default(),
            day: chrono::NaiveDate::from_ymd_opt(2027, 1, 2).unwrap(),
            tools: [(one, usage(30, 1.0)), (other, usage(12, 0.5))].into(),
            models: [(one, models(30, 1.0)), (other, models(12, 0.5))].into(),
        };
        let joined = join_qoder(&report).unwrap();
        assert_eq!(joined.tools, [(one, usage(42, 1.5))].into());
        assert_eq!(joined.models, [(one, models(42, 1.5))].into());
        report.tools.insert(other, usage(u64::MAX, 0.5));
        assert!(join_qoder(&report).is_none());
    }

    #[test]
    fn an_open_tool_switches_between_its_tokens_and_models() {
        let mut totals = [0; Tool::ALL.len()];
        totals[Tool::Codex.index()] = 1000;
        totals[Tool::Claude.index()] = 40;
        let report = ModelReport {
            unsorted: Default::default(),
            timing: Default::default(),
            day: chrono::NaiveDate::from_ymd_opt(2027, 1, 2).unwrap(),
            tools: [
                (Tool::Codex, usage(1000, 1.0)),
                (Tool::Claude, usage(40, 0.1)),
            ]
            .into(),
            models: [(
                Tool::Codex,
                BTreeMap::from([
                    ("gpt-5.4".to_owned(), usage(700, 0.5)),
                    ("gpt-5.4-mini".to_owned(), usage(5, 0.2)),
                ]),
            )]
            .into(),
        };
        let root = tempfile::tempdir().unwrap();
        let currency = currency::Settings::open(root.path()).display();
        let aliases = [("gpt-5.4".to_owned(), "Daily".to_owned())].into();
        let ctx = Context::default();
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        let mut view = View::default();
        let mut draw = |events| {
            let tools = [Tool::Codex, Tool::Claude];
            let content = |ui: &mut Ui| {
                view.show(ui, &tools, (totals, 0), Some(&report), currency, &aliases);
                if view.switch {
                    view.switch(ui, 200.0);
                }
            };
            frame(&ctx, events, content).0
        };
        let has = |texts: &[(String, Rect)], text| texts.iter().any(|(shown, _)| shown == text);
        draw(Vec::new());
        let texts = draw(Vec::new());
        assert!(!has(&texts, "Models"));
        draw(press(&texts, "Codex"));
        let texts = draw(Vec::new());
        assert!(has(&texts, "Input (Cache Miss)") && has(&texts, "100%"));
        draw(press(&texts, "Models"));
        let texts = draw(Vec::new());
        assert!(!has(&texts, "Input (Cache Miss)"));
        for text in [
            "Daily",
            "70%",
            "700",
            "gpt-5.4-mini",
            "<1%",
            "Unclassified",
            "295",
        ] {
            assert!(has(&texts, text), "{text} {texts:?}");
        }
        // Claude Code has no models here, so it shows its tokens and no switch.
        draw(press(&texts, "Claude"));
        let texts = draw(Vec::new());
        assert!(has(&texts, "Input (Cache Miss)") && !has(&texts, "Models"));
    }

    #[test]
    fn an_open_tool_and_the_switch_fit_in_every_language_and_text_size() {
        let mut totals = [0; Tool::ALL.len()];
        totals[Tool::Claude.index()] = 1_234_567_890;
        let used = usage(234_567_890, 1234.5);
        let used = ModelUsage {
            tokens: Tokens {
                output: 1_000_000,
                cache_read: 900_000_000,
                ..used.tokens
            },
            ..used
        };
        let report = ModelReport {
            unsorted: Default::default(),
            timing: Default::default(),
            day: chrono::NaiveDate::from_ymd_opt(2027, 1, 2).unwrap(),
            tools: [(Tool::Claude, used)].into(),
            models: [(
                Tool::Claude,
                [("claude-sonnet-4-6".to_owned(), used)].into(),
            )]
            .into(),
        };
        let root = tempfile::tempdir().unwrap();
        let currency = currency::Settings::open(root.path()).display();
        let aliases = Default::default();
        for language in [
            Language::English,
            Language::TraditionalChinese,
            Language::SimplifiedChinese,
            Language::Korean,
            Language::Japanese,
            Language::Portuguese,
            Language::Spanish,
        ] {
            let ctx = Context::default();
            let mut locale = desktop_locale::Settings::open(root.path(), &ctx, true);
            assert!(locale.choose(language, &ctx));
            for size in TextSize::CHOICES {
                size.apply(&ctx);
                ctx.all_styles_mut(|style| style.animation_time = 0.0);
                let mut view = View {
                    open: Some(Tool::Claude.id().to_owned()),
                    ..View::default()
                };
                let mut draw = || {
                    let content = |ui: &mut Ui| {
                        let tools = [Tool::Claude];
                        view.show(ui, &tools, (totals, 0), Some(&report), currency, &aliases);
                        view.switch(ui, 200.0);
                    };
                    galleys(&ctx, RawInput::default(), content).0
                };
                draw();
                let texts = draw();
                let line = |name: &str| {
                    let found = texts.iter().find(|(text, _)| text.text() == name);
                    found
                        .unwrap_or_else(|| panic!("{language:?} {size:?} {name}"))
                        .1
                };
                let names = [
                    "Input (Cache Hit)",
                    "Input (Cache Miss)",
                    "Output",
                    "Tokens",
                ];
                let lines = names.map(|name| line(language.phrase(name)));
                // A name on two lines moves the next one down.
                for pair in lines.windows(2) {
                    assert!(
                        pair[0].bottom() <= pair[1].top() + 1.0,
                        "{language:?} {size:?}"
                    );
                }
                let models = line(language.text(Text::Models));
                assert!(lines[3].right() + 10.0 <= models.left());
                for (text, place) in &texts {
                    let name = text.text();
                    assert!(!text.elided, "{language:?} {size:?} {name}");
                    assert!(place.right() <= 341.0, "{language:?} {size:?} {name}");
                }
            }
        }
    }
}
