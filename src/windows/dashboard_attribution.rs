use super::activity_stage::Metric;
use super::appearance::Palette;
use super::{currency, detail_tokens, model_settings};
use crate::desktop_locale::{self, Text};
use crate::scanner_report::ModelUsage;
use crate::usage::{ByTool, ModelReport, Tool, dashboard_token_parts};
use eframe::egui::{self, RichText, Ui};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Key {
    Tool(Tool),
    Model(String),
}

impl Key {
    fn id(&self) -> (&'static str, &str) {
        match self {
            Self::Tool(tool) => ("tool", tool.id()),
            Self::Model(model) => ("model", model),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub(super) struct Usage {
    pub(super) tokens: u128,
    pub(super) cost: Option<f64>,
    pub(super) unpriced: u128,
    parts: [u128; 4],
}

impl Usage {
    fn from_report(row: &ModelUsage) -> Self {
        Self {
            tokens: row.tokens.total().into(),
            cost: Some(row.cost_usd),
            unpriced: row.unpriced_tokens.into(),
            parts: dashboard_token_parts(&row.tokens),
        }
    }

    fn add(&mut self, row: Self) {
        self.tokens += row.tokens;
        self.cost = Some(self.cost.unwrap_or_default() + row.cost.unwrap_or_default());
        self.unpriced += row.unpriced;
        for (total, amount) in self.parts.iter_mut().zip(row.parts) {
            *total += amount;
        }
    }

    fn known_cost(self) -> Option<f64> {
        self.cost.filter(|cost| *cost != 0.0 || self.unpriced == 0)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Row {
    pub(super) key: Key,
    pub(super) label: String,
    pub(super) tool: Tool,
    pub(super) usage: Usage,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub(super) struct Frame {
    total: Option<u128>,
    cost: Option<f64>,
    cost_shares: bool,
    pub(super) tools: Vec<Row>,
    pub(super) models: Vec<Row>,
    #[serde(skip)]
    pub(super) links: BTreeMap<Tool, Vec<Row>>,
}

impl Frame {
    pub(super) fn new(
        counts: Option<ByTool<u128>>,
        report: Option<&ModelReport>,
        aliases: &model_settings::Aliases,
    ) -> Self {
        let report = report.filter(|report| Some(report.tool_totals()) == counts);
        let mut frame = Self {
            total: counts.map(|counts| counts.into_iter().sum()),
            ..Self::default()
        };
        if let Some(report) = report {
            let (cost, unpriced) = report.pricing_totals();
            frame.cost = cost.is_finite().then_some(cost);
            frame.cost_shares = unpriced == 0 && frame.cost.is_some_and(|cost| cost > 0.0);
            let mut models: BTreeMap<&str, (Usage, Tool, u128)> = BTreeMap::new();
            for (&tool, usages) in &report.models {
                for (model, usage) in usages {
                    let usage = Usage::from_report(usage);
                    if usage.tokens == 0 && usage.known_cost().unwrap_or_default() == 0.0 {
                        continue;
                    }
                    let entry = models.entry(model).or_insert((Usage::default(), tool, 0));
                    entry.0.add(usage);
                    if usage.tokens > entry.2 {
                        entry.1 = tool;
                        entry.2 = usage.tokens;
                    }
                    frame
                        .links
                        .entry(tool)
                        .or_default()
                        .push(model_row(model, tool, usage, aliases));
                }
            }
            frame.models = models
                .into_iter()
                .map(|(model, (usage, tool, _))| model_row(model, tool, usage, aliases))
                .collect();
        }
        for (tool, tokens) in Tool::ALL
            .into_iter()
            .zip(counts.unwrap_or([0; Tool::ALL.len()]))
        {
            let usage = report.and_then(|report| report.tools.get(&tool)).map_or(
                Usage {
                    tokens,
                    ..Usage::default()
                },
                Usage::from_report,
            );
            if tokens > 0 || usage.known_cost().unwrap_or_default() != 0.0 {
                frame.tools.push(tool_row(tool, usage));
            }
        }
        frame
    }

    fn share(&self, metric: Metric, usage: Usage) -> Option<f64> {
        match metric {
            Metric::Tokens => self
                .total
                .filter(|&total| total > 0)
                .map(|total| usage.tokens as f64 / total as f64),
            Metric::Cost if self.cost_shares => Some(usage.known_cost()? / self.cost?),
            Metric::Cost => None,
        }
    }

    fn row(&self, key: &Key) -> Option<&Row> {
        self.tools
            .iter()
            .chain(&self.models)
            .find(|row| row.key == *key)
    }
}

fn model_row(model: &str, tool: Tool, usage: Usage, aliases: &model_settings::Aliases) -> Row {
    Row {
        key: Key::Model(model.to_owned()),
        label: model_settings::label(aliases, model).to_owned(),
        tool,
        usage,
    }
}

fn tool_row(tool: Tool, usage: Usage) -> Row {
    Row {
        key: Key::Tool(tool),
        label: tool.name().to_owned(),
        tool,
        usage,
    }
}

fn ranked<'a>(rows: impl IntoIterator<Item = &'a Row>, metric: Metric) -> Vec<&'a Row> {
    let mut rows: Vec<_> = rows
        .into_iter()
        .filter(|row| metric == Metric::Cost || row.usage.tokens > 0)
        .collect();
    rows.sort_by(|a, b| {
        let cost = if metric == Metric::Cost {
            b.usage
                .cost
                .unwrap_or_default()
                .total_cmp(&a.usage.cost.unwrap_or_default())
        } else {
            std::cmp::Ordering::Equal
        };
        cost.then_with(|| b.usage.tokens.cmp(&a.usage.tokens))
    });
    rows
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum Group {
    #[default]
    All,
    Tools,
    Models,
}

pub(super) struct View {
    group: Group,
    metric: Metric,
    selected: Option<Key>,
    opener: Option<egui::Id>,
    focus_close: bool,
}

impl Default for View {
    fn default() -> Self {
        Self {
            group: Group::All,
            metric: Metric::Tokens,
            selected: None,
            opener: None,
            focus_close: false,
        }
    }
}

impl View {
    pub(super) fn open_flow_detail(&mut self, key: Key, opener: egui::Id) {
        self.selected = Some(key);
        self.opener = Some(opener);
        self.focus_close = true;
    }

    pub(super) fn close_detail(&mut self) {
        self.selected = None;
        self.opener = None;
        self.focus_close = false;
    }

    fn dismiss_detail(&mut self, ui: &Ui) {
        if let Some(opener) = self.opener {
            ui.memory_mut(|memory| memory.request_focus(opener));
            ui.ctx().request_repaint();
        }
        self.close_detail();
    }

    pub(super) fn draw(&mut self, ui: &mut Ui, frame: &Frame, display: currency::Display) {
        let language = desktop_locale::language(ui);
        let units = detail_tokens::Mode::read(ui);
        ui.horizontal_wrapped(|ui| {
            ui.strong(language.text(Text::DashboardAttribution));
            for (metric, text) in [
                (Metric::Tokens, Text::DashboardActivityTokens),
                (Metric::Cost, Text::DashboardActivityCost),
            ] {
                ui.selectable_value(&mut self.metric, metric, language.text(text));
            }
            ui.separator();
            for (group, text) in [
                (Group::All, Text::DashboardAttributionAll),
                (Group::Tools, Text::Tools),
                (Group::Models, Text::Models),
            ] {
                ui.selectable_value(&mut self.group, group, language.text(text));
            }
        });

        if self.group != Group::Models {
            self.draw_group(ui, frame, &frame.tools, Text::Tools, display);
        }
        if self.group != Group::Tools {
            self.draw_group(ui, frame, &frame.models, Text::Models, display);
        }

        let Some(row) = self.selected.as_ref().and_then(|key| frame.row(key)) else {
            self.dismiss_detail(ui);
            return;
        };
        let mut next = None;
        let id = ui.make_persistent_id("attribution-detail");
        let bounds = ui.ctx().content_rect();
        let width = (bounds.width() - 52.0).clamp(100.0, 386.0);
        let height = (bounds.height() - 100.0).max(80.0);
        let focus_close = std::mem::take(&mut self.focus_close);
        let modal = egui::Modal::new(id)
            .area(
                egui::Modal::default_area(id)
                    .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-14.0, 48.0)),
            )
            .show(ui.ctx(), |ui| {
                ui.set_width(width);
                let close = ui.button(language.text(Text::DashboardActivityClose));
                if focus_close {
                    close.request_focus();
                }
                if close.clicked() {
                    ui.close();
                }
                ui.heading(&row.label);
                egui::ScrollArea::vertical()
                    .max_height(height)
                    .show(ui, |ui| {
                        let cost = row.usage.known_cost().map_or_else(
                            || language.text(Text::CostUnavailable).to_owned(),
                            |cost| display.dashboard_cost(language, cost),
                        );
                        let tokens = language.count(row.usage.tokens);
                        let share = share_text(frame.share(Metric::Tokens, row.usage));
                        ui.label(format!(
                            "{tokens} {} · {cost} · {share}",
                            language.text(Text::Tokens)
                        ));
                        if row.usage.unpriced > 0 && row.usage.known_cost().is_some() {
                            ui.small(language.text(Text::DashboardActivityPartial));
                        }
                        for (label, amount) in [
                            Text::RibbonInput,
                            Text::RibbonCacheRead,
                            Text::RibbonCacheWrite,
                            Text::RibbonOutput,
                        ]
                        .into_iter()
                        .zip(row.usage.parts)
                        .filter(|(_, amount)| *amount > 0)
                        {
                            ui.label(format!(
                                "{}  {}",
                                language.text(label),
                                language.count(amount)
                            ));
                        }
                        let related = match &row.key {
                            Key::Tool(tool) => frame
                                .links
                                .get(tool)
                                .into_iter()
                                .flatten()
                                .cloned()
                                .collect(),
                            Key::Model(_) => frame
                                .links
                                .iter()
                                .filter_map(|(&tool, rows)| {
                                    rows.iter()
                                        .find(|related| related.key == row.key)
                                        .map(|related| tool_row(tool, related.usage))
                                })
                                .collect::<Vec<_>>(),
                        };
                        let group = match row.key {
                            Key::Tool(_) => Text::Models,
                            Key::Model(_) => Text::Tools,
                        };
                        if !related.is_empty() {
                            ui.separator();
                            ui.strong(language.text(group));
                            for related in ranked(&related, Metric::Tokens).into_iter().take(8) {
                                let count = units.compact_count(related.usage.tokens, language);
                                let fraction =
                                    Some(related.usage.tokens as f64 / row.usage.tokens as f64)
                                        .filter(|value| value.is_finite());
                                let button = ui
                                    .scope_builder(
                                        egui::UiBuilder::new().scope_id(ui.make_persistent_id((
                                            "related-attribution",
                                            related.key.id(),
                                        ))),
                                        |ui| {
                                            ui.button(format!(
                                                "{}  {count}  {}",
                                                related.label,
                                                share_text(fraction)
                                            ))
                                        },
                                    )
                                    .inner;
                                if button.clicked() {
                                    next = Some(related.key.clone());
                                }
                            }
                        }
                    });
            });
        if modal.should_close() {
            self.dismiss_detail(ui);
        } else if let Some(key) = next {
            self.selected = Some(key);
            self.focus_close = true;
        }
    }

    fn draw_group(
        &mut self,
        ui: &mut Ui,
        frame: &Frame,
        rows: &[Row],
        group: Text,
        display: currency::Display,
    ) {
        let language = desktop_locale::language(ui);
        let palette = Palette::workspace(ui);
        let units = detail_tokens::Mode::read(ui);
        ui.small(RichText::new(language.text(group)).strong());
        if rows.is_empty() {
            ui.small(language.text(if frame.total == Some(0) {
                Text::DashboardActivityMissing
            } else {
                Text::UsageUnavailable
            }));
        }
        let limit = if self.group == Group::All {
            6
        } else {
            usize::MAX
        };
        for row in ranked(rows, self.metric).into_iter().take(limit) {
            let share = frame.share(self.metric, row.usage);
            let fraction = share.unwrap_or_default().clamp(0.0, 1.0) as f32;
            let share = share_text(share);
            let value = match self.metric {
                Metric::Tokens => units.compact_count(row.usage.tokens, language),
                Metric::Cost => row.usage.known_cost().map_or_else(
                    || "—".to_owned(),
                    |cost| display.dashboard_cost(language, cost),
                ),
            };
            let row_id = ui.make_persistent_id(("attribution-row", row.key.id()));
            ui.scope_builder(egui::UiBuilder::new().scope_id(row_id), |ui| {
                ui.horizontal(|ui| {
                    let width = ui.available_width();
                    let name = egui::Button::new(
                        RichText::new(&row.label).color(palette.tool_color(row.tool)),
                    )
                    .truncate();
                    let button = ui.add_sized([width * 0.38, 20.0], name);
                    button.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::Role::Button,
                            true,
                            format!("{} · {value} · {share}", row.label),
                        )
                    });
                    let button = button.on_hover_text(&row.label);
                    if button.clicked() {
                        self.selected = Some(row.key.clone());
                        self.opener = Some(button.id);
                        self.focus_close = true;
                    }
                    ui.add(
                        egui::ProgressBar::new(fraction)
                            .desired_width(width * 0.23)
                            .desired_height(4.0)
                            .fill(palette.tool_color(row.tool)),
                    );
                    ui.label(value);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.small(share);
                    });
                })
            });
        }
    }
}

fn share_text(share: Option<f64>) -> String {
    share.map_or_else(|| "—".to_owned(), |share| format!("{:.1}%", 100.0 * share))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner_report::{Tokens, core_counts};
    use egui::accesskit::{Action, ActionRequest, NodeId, Role, TreeId, TreeUpdate};

    fn usage(tokens: u64, usd: f64, unpriced: u64) -> ModelUsage {
        ModelUsage {
            tokens: Tokens {
                input: tokens,
                ..Tokens::default()
            },
            cost_usd: usd,
            unpriced_tokens: unpriced,
        }
    }

    #[test]
    fn attribution_ranks_each_metric_and_keeps_the_full_range_denominator() {
        let (codex, claude) = (usage(280, 0.002, 0), usage(210, 0.003, 0));
        let mut report = ModelReport {
            day: chrono::NaiveDate::from_ymd_opt(2026, 12, 15).unwrap(),
            tools: [(Tool::Codex, codex), (Tool::Claude, claude)].into(),
            models: [
                (Tool::Codex, [("codex-fixture".to_owned(), codex)].into()),
                (Tool::Claude, [("claude-fixture".to_owned(), claude)].into()),
            ]
            .into(),
            timing: None,
        };
        let aliases = [("claude-fixture".to_owned(), "My Claude".to_owned())].into();
        let counts = Some(core_counts(280, 210));
        let frame = Frame::new(counts, Some(&report), &aliases);
        let by_tokens = ranked(&frame.tools, Metric::Tokens);
        assert_eq!(by_tokens[0].key, Key::Tool(Tool::Codex));
        assert_eq!(
            share_text(frame.share(Metric::Tokens, by_tokens[0].usage)),
            "57.1%"
        );
        let by_cost = ranked(&frame.models, Metric::Cost);
        assert_eq!(by_cost[0].key, Key::Model("claude-fixture".to_owned()));
        assert_eq!(by_cost[0].label, "My Claude");
        assert_eq!(
            share_text(frame.share(Metric::Cost, by_cost[0].usage)),
            "60.0%"
        );
        assert_eq!(frame.links[&Tool::Claude][0].usage.parts, [210, 0, 0, 0]);

        let unpriced = usage(210, 0.0, 210);
        report.tools.insert(Tool::Claude, unpriced);
        report
            .models
            .get_mut(&Tool::Claude)
            .unwrap()
            .insert("claude-fixture".to_owned(), unpriced);
        let partial = Frame::new(counts, Some(&report), &aliases);
        assert!(
            partial
                .tools
                .iter()
                .all(|row| partial.share(Metric::Cost, row.usage).is_none())
        );
        assert_eq!(partial.tools[0].usage.known_cost(), Some(0.002));
        assert_eq!(partial.tools[1].usage.known_cost(), None);

        let retained = Frame::new(Some(core_counts(280, 410)), Some(&report), &aliases);
        assert!(retained.models.is_empty());
        assert_eq!(retained.tools[1].usage.tokens, 410);
        assert_eq!(retained.tools[1].usage.known_cost(), None);
        assert_eq!(
            share_text(retained.share(Metric::Tokens, retained.tools[1].usage)),
            "59.4%"
        );
    }

    #[test]
    fn ranking_changes_keep_the_row_identity_and_the_drawer_returns_focus() {
        let dir = tempfile::tempdir().unwrap();
        let display = currency::Settings::open(dir.path()).display();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut view = View::default();
        let aliases = model_settings::Aliases::default();
        let first = Frame::new(Some(core_counts(280, 210)), None, &aliases);
        let reversed = Frame::new(Some(core_counts(180, 210)), None, &aliases);
        let mut run = |frame: &Frame, events: Vec<egui::Event>| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| view.draw(ui, frame, display),
            );
            output.textures_delta.clear();
            output.platform_output.accesskit_update.unwrap()
        };
        let find_button = |update: &TreeUpdate, prefix: &str| {
            let buttons: Vec<_> = update
                .nodes
                .iter()
                .filter(|(_, node)| node.role() == Role::Button)
                .filter_map(|(id, node)| Some((*id, node.label()?)))
                .collect();
            buttons
                .iter()
                .find(|(_, label)| label.starts_with(prefix))
                .unwrap_or_else(|| panic!("Missing {prefix:?} in {buttons:?}"))
                .0
        };
        let first_draw = run(&first, Vec::new());
        let codex = find_button(&first_draw, "Codex ·");
        let reordered = run(&reversed, Vec::new());
        assert_eq!(find_button(&reordered, "Codex ·"), codex);

        let click = |target_node: NodeId| {
            egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node,
                data: None,
            })
        };
        run(&reversed, vec![click(codex)]);
        let opened = run(&reversed, Vec::new());
        let close = find_button(&opened, "Close");
        assert_eq!(opened.focus, close);
        let closed = run(&reversed, vec![click(close)]);
        assert_eq!(closed.focus, codex);
    }
}
