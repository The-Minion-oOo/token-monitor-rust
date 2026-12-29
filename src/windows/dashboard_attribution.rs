use super::activity_stage::Metric;
use super::appearance::Palette;
use super::dashboard_details::Item;
use super::dashboard_drawer::{self as drawer, BarRow, Mark, OVERVIEW_COLUMNS};
use super::{currency, detail_tokens, model_settings, motion};
use crate::desktop_locale::{self, Text};
use crate::desktop_look::{bold, capitals, heavy_font, rows as controls, scaled};
use crate::scanner_report::ModelUsage;
use crate::usage::{ByTool, ModelReport, Tool, dashboard_token_parts};
use eframe::egui::{self, RichText, Ui};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Key {
    Tool(Tool),
    Model(String),
}

impl Key {
    pub(super) fn id(&self) -> (&'static str, &str) {
        match self {
            Self::Tool(tool) => ("tool", tool.id()),
            Self::Model(model) => ("model", model),
        }
    }

    pub(super) fn item(&self) -> Item {
        match self {
            Self::Tool(tool) => Item::Tool(*tool),
            Self::Model(model) => Item::Model(model.clone()),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub(super) struct Usage {
    pub(super) tokens: u128,
    pub(super) cost: Option<f64>,
    pub(super) unpriced: u128,
    pub(super) parts: [u128; 4],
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

    pub(super) fn known_cost(self) -> Option<f64> {
        self.cost.filter(|cost| *cost != 0.0 || self.unpriced == 0)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Row {
    pub(super) key: Key,
    pub(super) label: String,
    pub(super) tool: Option<Tool>,
    pub(super) usage: Usage,
}

impl Row {
    pub(super) fn color(&self, palette: Palette) -> egui::Color32 {
        match &self.key {
            Key::Tool(tool) => palette.tool_color(*tool),
            Key::Model(model) => palette.model_color(model),
        }
    }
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
        Self::build(
            counts.map(|counts| counts.into_iter().sum()),
            counts,
            report,
            aliases,
        )
    }

    pub(super) fn scoped(
        total: Option<u128>,
        counts: Option<ByTool<u128>>,
        report: Option<&ModelReport>,
        aliases: &model_settings::Aliases,
    ) -> Self {
        let report = report.filter(|report| Some(report.total_tokens()) == total);
        let counts = report.map(ModelReport::tool_totals).or(counts);
        Self::build(total, counts, report, aliases)
    }

    fn build(
        total: Option<u128>,
        counts: Option<ByTool<u128>>,
        report: Option<&ModelReport>,
        aliases: &model_settings::Aliases,
    ) -> Self {
        let mut frame = Self {
            total,
            ..Self::default()
        };
        if let Some(report) = report {
            let (cost, unpriced) = report.pricing_totals();
            frame.cost = cost.is_finite().then_some(cost);
            frame.cost_shares = unpriced == 0 && frame.cost.is_some_and(|cost| cost > 0.0);
            let mut models: BTreeMap<&str, (Usage, Option<Tool>, u128)> = BTreeMap::new();
            for (model, usage) in &report.unsorted.models {
                models.insert(model, (Usage::from_report(usage), None, 0));
            }
            for (&tool, usages) in &report.models {
                for (model, usage) in usages {
                    let usage = Usage::from_report(usage);
                    if usage.tokens == 0 && usage.known_cost().unwrap_or_default() == 0.0 {
                        continue;
                    }
                    let entry = models.entry(model).or_default();
                    entry.0.add(usage);
                    if usage.tokens > entry.2 {
                        entry.1 = Some(tool);
                        entry.2 = usage.tokens;
                    }
                    frame.links.entry(tool).or_default().push(model_row(
                        model,
                        Some(tool),
                        usage,
                        aliases,
                    ));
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
            Metric::Cost if self.cost_shares && usage.unpriced == 0 => {
                Some(usage.known_cost()? / self.cost?)
            }
            Metric::Cost => None,
        }
    }

    pub(super) fn token_share(&self, usage: Usage) -> String {
        share_text(self.share(Metric::Tokens, usage))
    }

    pub(super) fn row(&self, key: &Key) -> Option<&Row> {
        self.tools
            .iter()
            .chain(&self.models)
            .find(|row| row.key == *key)
    }

    /// The models of a tool, or the tools that used a model, the largest first.
    pub(super) fn linked(&self, row: &Row) -> Vec<Row> {
        let mut linked: Vec<_> = match &row.key {
            Key::Tool(tool) => self
                .links
                .get(tool)
                .into_iter()
                .flatten()
                .cloned()
                .collect(),
            Key::Model(_) => self
                .links
                .iter()
                .filter_map(|(&tool, rows)| {
                    let same = rows.iter().find(|other| other.key == row.key)?;
                    Some(tool_row(tool, same.usage))
                })
                .collect(),
        };
        linked.retain(|row| row.usage.tokens > 0);
        linked.sort_by_key(|row| Reverse(row.usage.tokens));
        linked
    }
}

fn model_row(
    model: &str,
    tool: Option<Tool>,
    usage: Usage,
    aliases: &model_settings::Aliases,
) -> Row {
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
        tool: Some(tool),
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
}

impl Default for View {
    fn default() -> Self {
        Self {
            group: Group::All,
            metric: Metric::Tokens,
        }
    }
}

impl View {
    /// Returns the row that was clicked and its control.
    pub(super) fn draw(
        &mut self,
        ui: &mut Ui,
        frame: &Frame,
        conversations: Option<&ByTool<usize>>,
        display: currency::Display,
    ) -> Option<(Item, egui::Id)> {
        let language = desktop_locale::language(ui);
        let palette = Palette::workspace(ui);
        controls::strip_row(ui, 10.0, |ui| {
            ui.label(bold(ui, language.text(Text::DashboardAttribution)).size(scaled(ui, 12.0)));
            if frame.total == Some(0) {
                let empty =
                    RichText::new(language.text(Text::DashboardNoUsage)).size(scaled(ui, 11.0));
                ui.label(empty.color(palette.secondary));
            }
            let metrics = [
                (Metric::Tokens, language.text(Text::DashboardActivityTokens)),
                (Metric::Cost, language.text(Text::DashboardActivityCost)),
            ];
            let groups = [
                (Group::All, language.text(Text::DashboardAttributionAll)),
                (Group::Tools, language.text(Text::Tools)),
                (Group::Models, language.text(Text::Models)),
            ];
            let width = controls::segments_width(ui, 10.0, metrics.map(|(_, name)| name))
                + ui.spacing().item_spacing.x
                + controls::segments_width(ui, 10.0, groups.map(|(_, name)| name));
            controls::push_right(ui, width);
            controls::segments(ui, 10.0, &mut self.metric, &metrics);
            controls::segments(ui, 10.0, &mut self.group, &groups);
        });

        let tools = (Text::DashboardByTool, &frame.tools);
        let models = (Text::DashboardByModel, &frame.models);
        let groups = match self.group {
            Group::All => vec![tools, models],
            Group::Tools => vec![tools],
            Group::Models => vec![models],
        };
        let empty = groups.iter().all(|(_, rows)| rows.is_empty());
        let both = groups.len() > 1;
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut open = None;
        for (index, (heading, rows)) in groups.into_iter().enumerate() {
            ui.add_space(if index == 0 { 12.0 } else { 14.0 });
            let heading =
                capitals(ui, language.text(heading), 10.0, 0.06).font(heavy_font(ui, 10.0));
            ui.label(heading.color(palette.readable()));
            ui.add_space(4.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            if rows.is_empty() && frame.total != Some(0) {
                ui.small(language.text(Text::UsageUnavailable));
            }
            if empty {
                drawer::ghost_rows(ui, if both { 3 } else { 5 }, 26.0, drawer::ghost_bar_row);
            }
            let limit = if both { 6 } else { usize::MAX };
            let rows = ranked(rows, self.metric).into_iter().take(limit);
            for (place, row) in rows.enumerate() {
                let click = motion::reorder(ui, row.key.id(), place, |ui| {
                    self.row(ui, frame, row, conversations, display)
                });
                if click.clicked() {
                    open = Some((row.key.item(), click.id));
                }
            }
            ui.spacing_mut().item_spacing.y = 0.0;
        }
        open
    }

    fn row(
        &self,
        ui: &mut Ui,
        frame: &Frame,
        row: &Row,
        conversations: Option<&ByTool<usize>>,
        display: currency::Display,
    ) -> egui::Response {
        let language = desktop_locale::language(ui);
        let palette = Palette::workspace(ui);
        let share = frame.share(self.metric, row.usage);
        let value = match self.metric {
            Metric::Tokens => {
                detail_tokens::Mode::read(ui).compact_count(row.usage.tokens, language)
            }
            Metric::Cost => row.usage.known_cost().map_or_else(
                || "—".to_owned(),
                |cost| display.dashboard_cost(language, cost),
            ),
        };
        let color = row.color(palette);
        let (mark, sessions) = match row.key {
            Key::Tool(tool) => (
                Mark::tool(tool),
                conversations.map_or(0, |counts| counts[tool.index()]),
            ),
            Key::Model(ref model) => (Mark::model(model, color), 0),
        };
        let note = match sessions {
            0 => String::new(),
            1 => language.text(Text::DashboardOneSession).to_owned(),
            count => language
                .text(Text::DashboardSessionCount)
                .replace("{count}", &language.count(count as u128)),
        };
        let bar = BarRow {
            mark,
            label: &row.label,
            note: &note,
            fraction: share.unwrap_or_default() as f32,
            color,
            value: &value,
            share: &share_text(share),
            columns: OVERVIEW_COLUMNS,
        };
        bar.button(ui, ("attribution-row", row.key.id()), 30.0)
            .on_hover_text(&row.label)
    }
}

pub(super) fn share_text(share: Option<f64>) -> String {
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
            unsorted: Default::default(),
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
    fn scoped_rows_keep_unlinked_models_and_use_the_complete_token_total() {
        let codex = usage(40, 0.02, 0);
        let report = ModelReport {
            day: chrono::NaiveDate::from_ymd_opt(2026, 12, 15).unwrap(),
            tools: [(Tool::Codex, codex)].into(),
            models: Default::default(),
            timing: None,
            unsorted: crate::scanner_report::Unsorted {
                rest: usage(60, 0.0, 60),
                models: [("shared-model".to_owned(), usage(50, 0.0, 50))].into(),
                reported_price: Some((0.02, 60)),
            },
        };
        let aliases = Default::default();
        let scoped = Frame::scoped(Some(100), None, Some(&report), &aliases);
        let model = scoped.row(&Key::Model("shared-model".into())).unwrap();
        assert_eq!(model.tool, None);
        assert_eq!(model.usage.tokens, 50);
        assert!(scoped.linked(model).is_empty());
        assert_eq!(scoped.token_share(scoped.tools[0].usage), "40.0%");
        assert_eq!(scoped.share(Metric::Cost, scoped.tools[0].usage), None);
        let incomplete = Frame::scoped(None, Some(core_counts(40, 0)), Some(&report), &aliases);
        assert_eq!(incomplete.token_share(incomplete.tools[0].usage), "—");
        assert!(incomplete.models.is_empty());
    }

    #[test]
    fn ranking_changes_keep_the_row_identity_and_name_the_opened_row() {
        let dir = tempfile::tempdir().unwrap();
        let display = currency::Settings::open(dir.path()).display();
        let sessions = core_counts(1, 12);
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut view = View::default();
        let aliases = model_settings::Aliases::default();
        let first = Frame::new(Some(core_counts(280, 210)), None, &aliases);
        let reversed = Frame::new(Some(core_counts(180, 210)), None, &aliases);
        let mut run = |frame: &Frame, events: Vec<egui::Event>| {
            let mut opened = None;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| opened = view.draw(ui, frame, Some(&sessions), display),
            );
            output.textures_delta.clear();
            (output.platform_output.accesskit_update.unwrap(), opened)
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
        let (first_draw, _) = run(&first, Vec::new());
        let codex = find_button(&first_draw, "Codex · 1 session ·");
        find_button(&first_draw, "Claude · 12 sessions · 210 · 42.9%");
        let (reordered, _) = run(&reversed, Vec::new());
        assert_eq!(find_button(&reordered, "Codex ·"), codex);

        let click = |target_node: NodeId| {
            egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node,
                data: None,
            })
        };
        let (_, opened) = run(&reversed, vec![click(codex)]);
        let (item, control) = opened.unwrap();
        assert_eq!(item, Item::Tool(Tool::Codex));
        assert_eq!(control.accesskit_id(), codex);
    }
}
